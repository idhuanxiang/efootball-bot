import { useEffect, useRef, useState, type KeyboardEvent, type PointerEvent } from "react";
import { pauseAssist, assistBatch, previousLabels, listCaptures, readCapture, saveReview, verifyCandidate, type Catalog, type Frame, type Prediction } from "../api/yoloLab";
import { friendlyInvokeError } from "../api";
import { AccentButton, Card, GhostButton, Muted, SectionTitle } from "../components/ui";
import {
  captureTips, differences, mergeProposals, box, parse, moveBox, resizeBox, filterSamples, nextPending, history, record, undo, redo,
  draftKey, decodeDraft, validateRows, applyReview, type Draft, type LabelRow, type Point, type ReviewState, type ReviewReceipt,
} from "./yoloLabels";
import "./yoloLab.css";

const names = ["球员卡", "返回", "确认", "主菜单", "物品行", "弹窗面板", "焦点按钮", "活动卡片", "已领取", "加载标记", "跳过提示"];
const groups = [
  { label: "页面和物品", ids: [0,3,4,5,7] },
  { label: "按钮和跳过", ids: [1,2,10] },
  { label: "焦点和状态", ids: [6,8,9] },
];
const hints = ["列表中的一张球员卡", "返回键图标", "确认操作按钮", "主菜单入口", "物品列表整行",
  "前景弹窗完整外框", "当前获得焦点的按钮", "活动列表中的一张卡片", "已领取奖励的标志",
  "加载中的图标或动画区域", "过场动画跳过提示"];

const dateLabel = (s: string) => /^\d{8}$/.test(s) ? [s.slice(0, 4), s.slice(4, 6), s.slice(6)].join("-") : s;
const empty = (): Draft => ({ rows: [], negative: false });
const unsaved = new Map<string, Draft>();
const lastDraftKey = (sha: string) => "yolo11:last-draft:" + sha;

function getDraft(key: string): Draft | null {
  if (unsaved.has(key)) return unsaved.get(key)!;
  const value = localStorage.getItem(key);
  return value ? decodeDraft(value) : null;
}

function rememberDraft(sha: string, key: string, value: Draft) {
  try {
    localStorage.setItem(key, JSON.stringify(value));
    localStorage.setItem(lastDraftKey(sha), key);
    unsaved.delete(key);
    return true;
  } catch {
    // A full/disabled store must not lose the active window's edits.
    unsaved.set(key, value);
    return false;
  }
}

function forgetDraft(sha: string, key: string) {
  unsaved.delete(key);
  try {
    localStorage.removeItem(key);
    if (localStorage.getItem(lastDraftKey(sha)) === key) localStorage.removeItem(lastDraftKey(sha));
  } catch { /* The reviewed copy is already on disk. */ }
}

export default function YoloLab() {
  const [opened, setOpened] = useState(false);
  const [catalog, setCatalog] = useState<Catalog>();
  const [selected, setSelected] = useState("");
  const [retained, setRetained] = useState("");
  const [day, setDay] = useState("");
  const [classId, setClassId] = useState<number | null>(null);
  const [state, setState] = useState<ReviewState>("any");
  const [id, setId] = useState(5);
  const [reading, setReading] = useState(false);
  const [status, setStatus] = useState("");
  const [version, setVersion] = useState(0);
  const request = useRef(0);
  const navigation = useRef(0);
  const receiptsDuringRead = useRef<Map<string, ReviewReceipt> | null>(null);
  const pageOpen = useRef(false);

  function navigate(path?: string) {
    navigation.current++;
    setRetained("");
    if (path !== undefined) setSelected(path);
  }

  function acceptReview(receipt: ReviewReceipt, startedAt: number) {
    if (!pageOpen.current) return;
    // A scan started before this write can still return the previous revision.
    // Merge only receipts acknowledged during that scan, not historical ones.
    receiptsDuringRead.current?.set(receipt.sha, receipt);
    setCatalog(previous => previous ? applyReview(previous, receipt) : previous);
    if (startedAt === navigation.current) {
      setSelected(receipt.rel_path);
      setRetained(receipt.rel_path);
    }
  }

  async function reload(remount = false) {
    const seq = ++request.current;
    receiptsDuringRead.current = new Map();
    setReading(true);
    setStatus("");
    try {
      const { catalog: next, receipts } = await listCaptures();
      if (seq !== request.current) return;
      const newer = receipts.concat([...receiptsDuringRead.current?.values() ?? []]);
      setCatalog(newer.reduce(applyReview, next));
      if (remount && newer.length === 0) setVersion(n => n + 1);
    } catch (e) {
      if (seq === request.current) setStatus(friendlyInvokeError(e));
    } finally {
      if (seq === request.current) {
        receiptsDuringRead.current = null;
        setReading(false);
      }
    }
  }
  useEffect(() => {
    pageOpen.current = true;
    void reload();
    return () => { request.current++; pageOpen.current = false; };
  }, []);

  const [working, setWorking] = useState(false);
  const [progress, setProgress] = useState("");
  const stop = useRef(false);
  useEffect(() => () => { stop.current = true; }, []);
  async function batch() {
    stop.current = false;
    setWorking(true);
    const queue = files.filter(f => !f.reviewed && f.sha && !f.assisted);
    const totals = [0,0,0,0];
    const errors: string[] = [];
    try {
      for (let i=0; i<queue.length && !stop.current; i+=16) {
        setProgress("正在生成本机草稿 · " + i + " / " + queue.length);
        const data = await assistBatch(queue.slice(i,i+16));
        data.stats.forEach((n,j) => totals[j]+=n);
        errors.push(...data.errors);
      }
      if (!pageOpen.current) return;
      setProgress((stop.current ? "已暂停" : "完成") + " · " + totals[0] + " 张 · " + totals[1]
        + " 个候选框 · 低细节 " + totals[2] + " 张 · 无框 " + totals[3] + " 张"
        + (errors.length ? " · 异常 " + errors.length + " 张，首条 " + errors[0] : ""));
    } catch (e) { setProgress(friendlyInvokeError(e)); }
    finally {
      if (pageOpen.current) { await reload(true); setWorking(false); }
    }
  }
  const files = catalog?.items ?? [];
  const dates = Array.from(new Set(files.flatMap(item => item.dates?.length ? item.dates : [item.date]))).sort().reverse();
  const [style, setStyle] = useState("");
  const filtered = filterSamples(files, day, classId, state, retained);
  const styles = new Map<string,number>();
  for(const sample of filtered) for(const tag of sample.styles ?? []) {
    if(classId === null || tag.startsWith(classId + " · ")) styles.set(tag,(styles.get(tag) ?? 0)+1);
  }
  const activeStyle = styles.has(style) ? style : "";
  const visible = activeStyle ? filtered.filter(f=>f.styles?.includes(activeStyle)) : filtered;
  const active = visible.find(item => item.rel_path === selected) ?? visible[0];
  const rel = active?.rel_path ?? "";
  const index = visible.findIndex(item => item.rel_path === rel);
  const tips = captureTips(files);
  const pending = nextPending(visible, rel);
  const showingSavedOutsideFilter = !!active && active.rel_path === retained
    && filterSamples([active], day, classId, state).length === 0;
  const startedAt = navigation.current;

  return (
    <div className="yolo-lab space-y-3">
      <Card className="space-y-3">
        <div className="flex flex-wrap items-start justify-between gap-2">
          <div>
            <SectionTitle>建议补拍的画面</SectionTitle>
            <Muted>只需在「样本采集」抓拍清晰的游戏原图。相同页面优先拍不同样式，无需重复刷图。</Muted>
          </div>
          <GhostButton small disabled={working || reading} onClick={() => void reload(true)}>{reading ? "读取中…" : "刷新建议"}</GhostButton>
        </div>
        {catalog && <>
          {tips.length ? <ul className="list-disc pl-5 space-y-2">{tips.map(tip => <li key={tip}>{tip}</li>)}</ul>
            : <p>常见场景已有样本线索，遇到新样式或卡住的页面再拍即可。</p>}
          <Muted>建议参考本机已复核和预标注的画面，可能有遗漏。正式挂机与复核统一使用 11 类 YOLO 契约。</Muted>
          <Muted>高清原图 {catalog.total} 张 · 待 AI 复审 {catalog.pending} 张 · 已复核 {catalog.reviewed} 张</Muted>
        </>}
        <Muted>{catalog?.paused ? "自动预标注已暂停。" : "空闲时自动预标注。"} 无法判断的图片留待复审，无需你标框或查漏。图片仅保存在本机，不会自动上传。</Muted>
        {status && <div role="status">{status}</div>}
      </Card>
      <details className="yolo-details" onToggle={e => { if (e.currentTarget.open) setOpened(true); }}>
        <summary>高级工具 · 标注与验证</summary>
        <Card className="space-y-3">
        <div className="flex flex-wrap gap-2">
          {working ? <GhostButton small onClick={()=>{stop.current=true;setProgress("本批处理后暂停…");}}>暂停</GhostButton>
            : <AccentButton disabled={reading || !files.some(f=>!f.reviewed && !f.assisted)} onClick={()=>void batch()}>立即补扫</AccentButton>}
          <GhostButton small disabled={working || reading} onClick={() => void reload(true)}>{reading ? "读取中…" : "刷新采样"}</GhostButton>
        </div>
        <div className="flex flex-wrap items-center gap-2">
          <Muted>{catalog?.paused ? "本次运行已暂停自动预标注。" : "采样后空闲时自动出框，无需操作。"} 草稿留在本机等待 AI 复审，无框或不确定的图片保留为待定。</Muted>
          <GhostButton small disabled={!catalog || working} onClick={async()=>{
            try {
              const next = await pauseAssist(!catalog?.paused);
              setCatalog(c=>c && {...c,paused:next.paused});
            } catch(e){setProgress(friendlyInvokeError(e));}
          }}>{catalog?.paused?"恢复自动处理":"暂停自动处理"}</GhostButton>
        </div>
        {progress && <div role="status" className="text-sm break-all">{progress}</div>}
        {catalog && <>
          <dl className="yolo-metrics">
            <div><dt>高清样本</dt><dd>{catalog.total}</dd></div>
            <div><dt>待 AI 复审</dt><dd>{catalog.pending}</dd></div>
            <div><dt>已复核</dt><dd>{catalog.reviewed}</dd></div>
            <div><dt>已复核类别</dt><dd>{11-catalog.missing.length}</dd></div>
          </dl>
          {(catalog.skipped ?? 0) > 0 && <Muted>已跳过 {catalog.skipped} 张无法读取或不符合要求的图片。</Muted>}
          {(catalog.review_errors ?? 0) > 0 && <p role="alert" className="yolo-warning text-sm">
            跳过 {catalog.review_errors} 条异常复核记录；没有将它们改成待复核。请检查本地标注文件后再刷新。
          </p>}
          <details className="yolo-details">
            <summary>已复核类别数量（每图每类计一次）</summary>
            <p className="text-sm text-sec mt-2">
              {catalog.missing.length
                ? "本库暂未覆盖（无需凑齐）：" + catalog.missing.map(c => names[c]).join("、")
                : "11 类均已有复核标注。导出前仍需检查训练集和验证集是否各自覆盖。"}
            </p>
            <Muted>同一类别可有多种样式。外观分组仅供抽查，样式少的排在前面，不增加模型类别。</Muted>
            <ul className="yolo-counts mt-2">
              {names.map((name, c) => <li key={name}>
                <span>{c} {name}</span><span className="tabular-nums">{catalog.counts[c] ?? 0}</span>
              </li>)}
            </ul>
          </details>
          <div className="yolo-filters">
            <label>采集日期<select value={day} onChange={e => { navigate(); setDay(e.target.value); }}>
              <option value="">全部日期</option>
              {dates.map(d => <option value={d} key={d}>{dateLabel(d)}</option>)}
            </select></label>
            <label>类别<select value={classId ?? ""} onChange={e => { navigate(); setClassId(e.target.value === "" ? null : +e.target.value); }}>
              <option value="">全部类别</option>
              {groups.map(group=><optgroup key={group.label} label={group.label}>{group.ids.map(c=><option key={c} value={c}>{c} {names[c]}</option>)}</optgroup>)}
            </select></label>
            <label>外观提示<select value={activeStyle} onChange={e=>{navigate();setStyle(e.target.value);}}>
              <option value="">全部样式</option>
              {Array.from(styles).sort((a,b)=>a[1]-b[1]).map(([s,n])=><option key={s} value={s}>{s} · {n} 张</option>)}
            </select></label>
            <label>标注状态<select value={state} onChange={e => { navigate(); setState(e.target.value as ReviewState); }}>
              <option value="any">全部状态</option>
              <option value="pending">待 AI 复审</option>
              <option value="reviewed">已复核</option>
            </select></label>
          </div>
          <div className="yolo-navigation">
            <GhostButton small disabled={index <= 0} onClick={() => navigate(visible[index - 1].rel_path)}>上一张</GhostButton>
            {active && <select aria-label="采样图片" value={rel} onChange={e => navigate(e.target.value)}>
              {visible.map((f, i) => <option value={f.rel_path} key={f.rel_path}>
                {i + 1}/{visible.length} · {dateLabel(day || f.date)} · {f.rel_path.split("/").at(-1)}{showingSavedOutsideFilter && f.rel_path === rel ? "（已保存）" : ""}
              </option>)}
            </select>}
            <GhostButton small disabled={index < 0 || index >= visible.length - 1}
              onClick={() => navigate(visible[index + 1].rel_path)}>下一张</GhostButton>
            <GhostButton small disabled={!pending} onClick={() => pending && navigate(pending.rel_path)}>下一张待标注</GhostButton>
          </div>
        </>}
        <div role="status" className="text-sm text-sec break-words">
          {status || (!catalog && reading ? "正在读取采样目录…" : catalog && !active
            ? catalog.total ? "没有符合筛选条件的图片，请调整筛选。" : "还没有可标注的高清原图。请先到「样本采集」抓拍游戏。"
            : active ? (showingSavedOutsideFilter ? "已保存，保留当前图片供核对" : active.reviewed ? "已复核" : active.assisted ? "已预标注 · 待 AI 复审" : "待定 · 排队中") + " · " + active.width + " × " + active.height : "")}
        </div>
      </Card>
      {opened && active && <Editor key={rel + ":" + version} rel={rel} id={id} choose={setId} onSaved={(receipt) => acceptReview(receipt, startedAt)} />}
      </details>
    </div>
  );
}

type Drag = { kind: "draw"; start: Point; id: number }
  | { kind: "move" | "nw" | "se"; start: Point; row: LabelRow; index: number };
type Overlay = { row: LabelRow; index: number | null };
type ScreenMode = "fit" | number;

function Editor({ rel, id, choose, onSaved }: {
  rel: string; id: number; choose: (id: number) => void; onSaved: (receipt: ReviewReceipt) => void;
}) {
  const [frame, setFrame] = useState<Frame>();
  const [editing, setEditing] = useState(false);
  const [edits, setEdits] = useState(() => history(empty()));
  const [selected, setSelected] = useState<number | null>(null);
  const [previous,setPrevious] = useState(0);
  const [result, setResult] = useState<Prediction>();
  const [busy, setBusy] = useState<"save" | "verify" | null>(null);
  const [loaded, setLoaded] = useState(false);
  const [loadVersion, setLoadVersion] = useState(0);
  const [zoom, setZoom] = useState<ScreenMode>("fit");
  const [mode, setMode] = useState<"draw" | "move">("draw");
  const [preview, setPreview] = useState<Overlay>();
  const [msg, setMsg] = useState("");
  const [warning, setWarning] = useState("");
  const [stale, setStale] = useState<Draft | null>(null);
  const [hasDraft, setHasDraft] = useState(false);
  const [width, setWidth] = useState(0);
  const [hasConflict, setHasConflict] = useState(false);
  const alive = useRef(false);
  const inFlight = useRef(false);
  const drag = useRef<Drag | null>(null);
  const viewport = useRef<HTMLDivElement>(null);
  const layer = useRef<HTMLDivElement>(null);
  const stateRef = useRef(edits);
  const revision = frame?.revision ?? null;
  const key = frame ? draftKey(frame.sha, revision) : "";
  const { rows, negative } = edits.present;

  function setHistory(next: typeof edits) {
    stateRef.current = next;
    setEdits(next);
  }

  useEffect(() => {
    alive.current = true;
    let current = true;
    setMsg("");
    setWarning("");
    setLoaded(false);
    setFrame(undefined);
    setSelected(null);
    setStale(null);
    setHasConflict(false);
    setResult(undefined);
    readCapture(rel).then(f => {
      if (!current) return;
      const token = draftKey(f.sha, f.revision ?? null);
      let base = empty();
      try { base = { rows: parse(f.text), negative: f.reviewed && !f.text.trim() }; }
      catch (e) { setWarning(e instanceof Error ? e.message : "标注无法读取。"); }
      let saved: Draft | null = null;
      try {
        saved = getDraft(token);
        if (!saved && !f.reviewed) {
          // Recover previous versions' session-only drafts, if any.
          const legacy = sessionStorage.getItem("yolo11:" + f.sha);
          if (legacy !== null) saved = { rows: parse(legacy), negative: false };
        }
        const previous = localStorage.getItem(lastDraftKey(f.sha));
        if (previous?.startsWith("yolo11:draft:" + f.sha + ":") && previous !== token) setStale(getDraft(previous));
      } catch { setMsg("无法读取本机草稿，磁盘复核结果未改动。"); }
      setHasDraft(!!saved);
      setHistory(history(f.reviewed ? base : saved ?? base));
      setEditing(!f.reviewed);
      setFrame(f);
      setResult(f.auto ?? undefined);
      setPrevious(0);
    }).catch(e => {
      if (current) setMsg(friendlyInvokeError(e));
    });
    return () => { current = false; alive.current = false; };
  }, [rel, loadVersion]);

  function persist(next: typeof edits) {
    if (!frame || next === stateRef.current) return;
    setHistory(next);
    setHasDraft(true);
    if (!rememberDraft(frame.sha, key, next.present)) {
      setMsg("无法写入本机草稿。改动暂存在当前窗口中，请保存后再关闭。");
    } else {
      setMsg("");
    }
  }

  function update(next: Draft) {
    if (busy || !editing) return;
    try { validateRows(next.rows); } catch (e) { setMsg(e instanceof Error ? e.message : "标注无效"); return; }
    persist(record(stateRef.current, next));
  }

  function editRow(i: number, row: LabelRow) {
    update({ rows: stateRef.current.present.rows.map((old, index) => index === i ? row : old), negative: false });
  }

  function removeRow(i: number) {
    update({ rows: stateRef.current.present.rows.filter((_, index) => index !== i), negative: false });
    setSelected(null);
  }

  function startRevision() {
    try {
      const local = getDraft(key);
      if (local) setHistory(history(local));
    } catch { setMsg("暂时无法恢复本机修订草稿。"); }
    setEditing(true);
  }

  function cancelRevision() {
    if (!frame?.reviewed) return;
    setSelected(null);
    setEditing(false);
    try { setHistory(history({ rows: parse(frame.text), negative: !frame.text.trim() })); }
    catch { setHistory(history(empty())); }
  }

  async function run(action: "save" | "verify") {
    if (!frame || inFlight.current) return;
    if (action === "save" && (!editing || hasConflict || (frame.reviewed && !revision)
      || (!rows.length && !negative))) return;
    inFlight.current = true;
    setBusy(action);
    setMsg("");
    try {
      if (action === "verify") {
        setResult(undefined);
        const value = await verifyCandidate(rel, frame.sha);
        if (alive.current) setResult(value);
      } else {
        const saved = await saveReview(rel, frame.sha, rows, negative, revision);
        if (!saved.saved) throw Error("未收到复核保存回执，请先刷新核对。");
        forgetDraft(frame.sha, key);
        onSaved({ rel_path: rel, sha: frame.sha, revision: saved.revision ?? null, classes: rows.map(row => row[0]) });
        if (!alive.current) return;
        setSelected(null);
        setWarning("");
        setEditing(false);
        setHasDraft(false);
        setStale(null);
        setFrame({
          ...frame, reviewed: true, text: rows.map(row => row.join(" ")).join("\n"),
          revision: saved.revision ?? null,
          history_count: saved.history_count ?? (frame.history_count ?? 0) + (frame.reviewed ? 1 : 0),
        });
        setHistory(history({ rows, negative }));
        setMsg(frame.reviewed ? "修订已保存，上一版已保留。" : "已保存人工复核结果。");
        if (!saved.revision) {
          try {
            const updated = await readCapture(rel);
            if (alive.current) setFrame(updated);
          } catch {
            if (alive.current) setMsg("已保存。若要继续修订，请先重新读取。");
          }
        }
      }
    } catch (e) {
      if (alive.current) {
        const detail = friendlyInvokeError(e);
        if (action === "save" && /版本|修订冲突|已改变|已复核|revision|stale/i.test(detail)) setHasConflict(true);
        setMsg(detail);
      }
    } finally {
      inFlight.current = false;
      if (alive.current) setBusy(null);
    }
  }

  const readOnly = !loaded || !!busy || !editing;
  function point(e: PointerEvent<HTMLElement>): Point {
    const bounds = layer.current?.getBoundingClientRect();
    if (!bounds?.width || !bounds.height) return [0, 0];
    const clamp = (n: number) => Math.max(0, Math.min(1, n));
    return [clamp((e.clientX - bounds.left) / bounds.width), clamp((e.clientY - bounds.top) / bounds.height)];
  }
  function start(e: PointerEvent<HTMLElement>, kind: "draw" | "move" | "nw" | "se") {
    if (readOnly || !e.isPrimary || e.button !== 0 || !layer.current) return;
    if (kind === "draw") {
      if (rows.length >= 300) return;
      drag.current = { kind, start: point(e), id };
    } else {
      if (selected === null || !rows[selected]) return;
      drag.current = { kind, start: point(e), index: selected, row: rows[selected] };
    }
    viewport.current?.focus({ preventScroll: true });
    layer.current.setPointerCapture(e.pointerId);
    e.preventDefault();
  }
  function dragged(e: PointerEvent<HTMLElement>): Overlay | undefined {
    const d = drag.current;
    if (!d || !e.isPrimary) return;
    const pos = point(e);
    if (d.kind === "draw") return { row: box(d.id, d.start, pos), index: null };
    if (d.kind === "move") return { row: moveBox(d.row, pos[0] - d.start[0], pos[1] - d.start[1]), index: d.index };
    return { row: resizeBox(d.row, d.kind, pos), index: d.index };
  }
  function finish(e: PointerEvent<HTMLElement>) {
    const final = dragged(e);
    drag.current = null;
    setPreview(undefined);
    if (!final || readOnly || final.row[3] < .001 || final.row[4] < .001) return;
    if (final.index === null) {
      const current = stateRef.current.present.rows;
      update({ rows: [...current, final.row], negative: false });
      setSelected(current.length);
    } else {
      editRow(final.index, final.row);
    }
  }

  function keyboard(e: KeyboardEvent<HTMLDivElement>) {
    if (readOnly || (e.target instanceof HTMLElement && /INPUT|SELECT|TEXTAREA/.test(e.target.tagName))) return;
    if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "z") {
      e.preventDefault();
      persist(e.shiftKey ? redo(stateRef.current) : undo(stateRef.current));
      setSelected(null);
    } else if (selected !== null && rows[selected] && ["ArrowLeft", "ArrowRight", "ArrowUp", "ArrowDown"].includes(e.key)) {
      e.preventDefault();
      const n = e.shiftKey ? .01 : .002;
      editRow(selected, moveBox(rows[selected],
        e.key === "ArrowLeft" ? -n : e.key === "ArrowRight" ? n : 0,
        e.key === "ArrowUp" ? -n : e.key === "ArrowDown" ? n : 0));
    } else if (selected !== null && e.key === "Delete") {
      e.preventDefault();
      removeRow(selected);
    }
  }

  function accept(proposals:number[][]) {
    try {
      const next = mergeProposals(rows,proposals);
      if (next.length === rows.length) { setMsg("没有可新增的框"); return; }
      update({rows:next,negative:false});
    } catch(e) {setMsg(friendlyInvokeError(e));}
  }
  const diff = result ? differences(rows,result.suggestions) : null;
  const shape = ([, x, y, w, h]: LabelRow) => ({
    left: (x - w / 2) * 100 + "%", top: (y - h / 2) * 100 + "%",
    width: w * 100 + "%", height: h * 100 + "%",
  });
  if (!frame) return <Card>
    <p className="text-sm text-sec break-words" role="status">{msg || "正在载入原图…"}</p>
    {msg && <GhostButton small onClick={() => setLoadVersion(n => n + 1)}>重新读取</GhostButton>}
  </Card>;

  const displayWidth = zoom === "fit" ? "100%" : width * zoom / 100;
  return (
    <Card className="min-w-0 space-y-3">
      <div className="flex flex-wrap justify-between items-start gap-2">
        <div>
          <SectionTitle>{frame.reviewed ? editing ? "修订已复核标注" : "人工复核结果" : "复核原图"}</SectionTitle>
          <Muted>{frame.reviewed
            ? "已复核 · 保留 " + (frame.history_count ?? 0) + " 个历史版本。保存修订不会静默覆盖旧版。"
            : "拖动鼠标框出目标。实线是人工标注，虚线是候选预测，预测不会自动写入。"}</Muted>
        </div>
        {frame.reviewed && !editing && <GhostButton small disabled={!!busy || !revision} onClick={startRevision}>
          {hasDraft ? "继续修订草稿" : "开始修订"}
        </GhostButton>}
        {frame.reviewed && editing && <GhostButton small disabled={!!busy} onClick={cancelRevision}>退出修订，保留草稿</GhostButton>}
      </div>
      {warning && <p className="yolo-warning text-sm" role="alert">{warning}</p>}
      {stale && editing && <div className="flex flex-wrap gap-2 items-center">
        <Muted>检测到旧版本草稿，未自动套用。</Muted>
        <GhostButton small disabled={!!busy} onClick={() => { update(stale); setStale(null); }}>载入旧草稿供核对</GhostButton>
      </div>}
      {editing && <>
        <div className="yolo-classes" aria-label="标注类别">
          {names.map((name, c) => <button type="button" key={name} title={frame.classes[c]} aria-pressed={id === c}
            disabled={!!busy} onClick={() => choose(c)}>
            <span>{c} {name}</span>{rows.some(([k]) => k === c) && <span aria-label="本图已有标注">✓</span>}
          </button>)}
        </div>
        <Muted>当前类别：{id} {names[id]}。{hints[id]}。</Muted>
      </>}
      <div className="flex flex-wrap gap-2 items-center">
        <label className="yolo-zoom">图片缩放<select value={zoom} onChange={e => setZoom(e.target.value === "fit" ? "fit" : +e.target.value)}>
          <option value="fit">适应窗口</option>
          {[100, 125, 150, 200].map(n => <option key={n} value={n}>{n}%{n === 100 ? "（原图）" : ""}</option>)}
        </select></label>
        {editing && <>
          <button type="button" className="yolo-toggle" aria-pressed={mode === "draw"} disabled={readOnly} onClick={() => setMode("draw")}>绘制框</button>
          <button type="button" className="yolo-toggle" aria-pressed={mode === "move"} disabled={readOnly || selected === null} onClick={() => setMode("move")}>移动选中框</button>
          <GhostButton small disabled={readOnly || !edits.past.length} onClick={() => {
            persist(undo(stateRef.current)); setSelected(null);
          }}>撤销</GhostButton>
          <GhostButton small disabled={readOnly || !edits.future.length} onClick={() => {
            persist(redo(stateRef.current)); setSelected(null);
          }}>重做</GhostButton>
        </>}
      </div>
      <div className="yolo-canvas" ref={viewport} tabIndex={0} aria-label="标注原图。选中标注框后可用方向键微调。"
        onKeyDown={keyboard}>
        <div ref={layer} className={"yolo-image relative select-none " + (readOnly ? "" : mode === "draw" ? "cursor-crosshair touch-none" : "cursor-move touch-none")}
          style={{ width: displayWidth }}
          onPointerDown={e => start(e, mode)}
          onPointerMove={e => { if (drag.current) setPreview(dragged(e)); }}
          onLostPointerCapture={() => { drag.current = null; setPreview(undefined); }}
          onPointerCancel={() => { drag.current = null; setPreview(undefined); }}
          onPointerUp={finish}>
          <img alt="待复核游戏原图" draggable={false} className="block w-full pointer-events-none"
            src={"data:image/png;base64," + frame.image}
            onLoad={e => { setWidth(e.currentTarget.naturalWidth); setLoaded(true); }}
            onError={() => { setLoaded(false); setMsg("原图解码失败，请重新采集。"); }} />
          {loaded && rows.map((row, i) => {
            const value = preview?.index === i ? preview.row : row;
            return <div key={i} className={"yolo-box " + (selected === i ? "yolo-box-selected" : "")} style={shape(value)}>
              <span>{i + 1} · {names[row[0]]}</span>
              {selected === i && !readOnly && <>
                <button type="button" className="yolo-handle yolo-handle-nw" aria-label="拖动左上角缩放"
                  onPointerDown={e => { e.stopPropagation(); start(e, "nw"); }} />
                <button type="button" className="yolo-handle yolo-handle-se" aria-label="拖动右下角缩放"
                  onPointerDown={e => { e.stopPropagation(); start(e, "se"); }} />
              </>}
            </div>;
          })}
          {preview?.index === null && <div className="yolo-box yolo-box-selected" style={shape(preview.row)} />}
          {loaded && result?.suggestions.map(([c, x, y, w, h, confidence], i) =>
            <div key={i} className="yolo-box yolo-prediction" style={shape([c, x, y, w, h])}>
              <span>候选 · {names[c]} {Math.round(confidence * 100)}% {result.styles?.[i]}</span>
            </div>)}
        </div>
      </div>
      {!!rows.length && <div className="flex flex-wrap gap-2 items-center" aria-label="人工标注框">
        {rows.map(([c], i) => <button type="button" className="yolo-toggle" key={i} aria-pressed={selected === i} disabled={!!busy}
          onClick={() => setSelected(i === selected ? null : i)}>{i + 1} · {names[c]}</button>)}
      </div>}
      {selected !== null && rows[selected] && editing && <div className="yolo-selection">
        <label>第 {selected + 1} 框的类别<select value={rows[selected][0]} disabled={readOnly} onChange={e => {
          const row: LabelRow = [...rows[selected]];
          row[0] = +e.target.value;
          editRow(selected, row);
        }}>
          {names.map((name, c) => <option key={name} value={c}>{c} {name}</option>)}
        </select></label>
        <GhostButton small danger disabled={readOnly} onClick={() => removeRow(selected)}>删除选中框</GhostButton>
        <Muted>可拖动角点调整大小。焦点在原图时，方向键可微调选中框。</Muted>
      </div>}
      {editing && !rows.length && <label className="flex items-center gap-2 text-sm">
        <input type="checkbox" checked={negative} disabled={readOnly}
          onChange={e => update({ rows: [], negative: e.target.checked })} />明确确认图中没有标注目标
      </label>}
      {!editing && negative && <Muted>已确认无标注目标。</Muted>}
      <div className="flex flex-wrap gap-2 items-center">
        {editing && <AccentButton disabled={readOnly || hasConflict || (!rows.length && !negative)}
          onClick={() => void run("save")}>{frame.reviewed ? "保存修订并保留旧版" : "确认标注并保存"}</AccentButton>}
        <GhostButton small disabled={!loaded || !!busy} onClick={() => void run("verify")}>验证本地候选模型</GhostButton>
        {result && <GhostButton small onClick={() => setResult(undefined)}>隐藏候选框</GhostButton>}
        {(hasConflict || (frame.reviewed && !revision)) && <GhostButton small disabled={!!busy} onClick={() => setLoadVersion(n => n + 1)}>重新读取最新复核</GhostButton>}
      </div>
      {frame.auto?.baseline && <GhostButton small onClick={()=>setResult({spec:"11 类原始预测",suggestions:frame.auto?.baseline ?? []})}>11 类原始框</GhostButton>}
      {frame.auto && result!==frame.auto && <GhostButton small onClick={()=>setResult(frame.auto ?? undefined)}>查看 11 类及图像提示</GhostButton>}
      {result && diff && <>
        <Muted>{result.spec ?? "11 类模型与图像提示"} · {result.suggestions.length} 个候选框
          {!result.suggestions.length ? " · 待定，未识别到目标" : result.low_detail ? " · 待定，画面细节较少" : ""} · {frame.reviewed && !editing ? "对照已复核框" : "对照当前草稿"}
          ，多出 {diff.extra.length} 个，未匹配 {diff.missing.length} 个（同类 IoU ≥ 0.5）</Muted>
        {!readOnly && <div className="flex flex-wrap gap-2">
          <GhostButton small onClick={()=>accept(result.suggestions.filter(p=>p[5]>=0.8))}>采纳 ≥80% 到草稿</GhostButton>
          {diff.extra.map((p,i)=><GhostButton small key={i} onClick={()=>accept([p])}>＋ {names[p[0]]} {Math.round(p[5]*100)}%</GhostButton>)}
        </div>}
      </>}
      {editing && frame.reviewed && !!frame.history_count && <div className="flex items-center gap-2">
        <input type="number" className="bg-transparent w-20" aria-label="历史版本，0 为初版" min={0} max={frame.history_count-1}
          value={previous} onChange={e=>setPrevious(Number(e.target.value))}/>
        <GhostButton small disabled={readOnly} onClick={async()=>{
          setBusy("verify");
          try {
            const old=await previousLabels(rel,frame.sha,previous);
            if(alive.current) update({rows:parse(old.text),negative:false});
          } catch(e){setMsg(friendlyInvokeError(e));} finally {setBusy(null);}
        }}>载入历史框到草稿（0 为初版）</GhostButton>
      </div>}
      <Muted>候选模型文件：data/yolo11/candidate.onnx 和 classes.txt。未标注的修改先存在本机草稿中。</Muted>
      <p role="status" className="text-sm text-sec break-words">{busy === "save" ? "正在保存…" : busy === "verify" ? "正在验证候选模型…" : msg}</p>
    </Card>
  );
}
