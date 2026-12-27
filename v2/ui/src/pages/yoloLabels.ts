export type LabelRow = [number, number, number, number, number];
export type Point = [number, number];
export type ReviewState = "any" | "pending" | "reviewed";
export type SampleRecord = { rel_path: string; date: string; dates?: string[]; sha?: string; reviewed: boolean; classes: number[]; revision?: string | null };

const clamp = (n: number, lo = 0, hi = 1) => Math.max(lo, Math.min(hi, n));

export function box(id: number, [x, y]: Point, [u, v]: Point): LabelRow {
  const [a, b, c, d] = [x, y, u, v].map(n => clamp(n));
  return [id, (a + c) / 2, (b + d) / 2, Math.abs(a - c), Math.abs(b - d)];
}

export function moveBox(row: LabelRow, dx: number, dy: number): LabelRow {
  const [id, x, y, w, h] = row;
  return [id, clamp(x + dx, w / 2, 1 - w / 2), clamp(y + dy, h / 2, 1 - h / 2), w, h];
}

export function resizeBox(row: LabelRow, corner: "nw" | "se", point: Point): LabelRow {
  const [id, x, y, w, h] = row;
  const min = 0.001;
  const nw: Point = [x - w / 2, y - h / 2];
  const se: Point = [x + w / 2, y + h / 2];
  return corner === "nw"
    ? box(id, [Math.min(point[0], se[0] - min), Math.min(point[1], se[1] - min)], se)
    : box(id, nw, [Math.max(point[0], nw[0] + min), Math.max(point[1], nw[1] + min)]);
}

const numberToken = /^[+-]?(?:[0-9]+(?:\.[0-9]*)?|\.[0-9]+)(?:[eE][+-]?[0-9]+)?$/;
const invalid = "标注格式、类别或边界无效，请核对原标注。";

export function validateRows(value: unknown): LabelRow[] {
  if (!Array.isArray(value) || value.length > 300) throw Error(invalid);
  const seen = new Set<string>();
  return value.map(row => {
    if (!Array.isArray(row) || row.length !== 5
      || !row.every(n => typeof n === "number" && Number.isFinite(n))) throw Error(invalid);
    const [id, x, y, w, h] = row;
    if (!Number.isInteger(id) || id < 0 || id >= 11 || w < 0.00001 || h < 0.00001
      || x - w / 2 < -0.000001 || y - h / 2 < -0.000001
      || x + w / 2 > 1.000001 || y + h / 2 > 1.000001) throw Error(invalid);
    // Disk reviews normalize coordinates to eight decimals. A different spelling
    // or precision must not turn the same box into a second annotation.
    const canonical = [id, ...[x, y, w, h].map(n => (n === 0 ? 0 : n).toFixed(8))].join(" ");
    if (seen.has(canonical)) throw Error("发现重复标注框，请先移除重复项。");
    seen.add(canonical);
    return [id, x, y, w, h];
  });
}

export function parse(text: string): LabelRow[] {
  return validateRows(text.split(/\r?\n/).filter(line => line.trim()).map(line => {
    const tokens = line.trim().split(/\s+/);
    if (!/^[0-9]+$/.test(tokens[0]) || tokens.some(token => !numberToken.test(token))) throw Error(invalid);
    return tokens.map(Number);
  }));
}

export type ReviewReceipt = { rel_path: string; sha: string; revision: string | null; classes: number[] };
type CatalogRecord<T extends SampleRecord> = {
  items: T[]; counts: number[]; reviewed: number; pending: number; missing: number[];
};

function revisionIndex(revision: string | null | undefined): number | undefined {
  const index = revision?.match(/^([0-9]{8,10})-[a-f0-9]{64}$/)?.[1];
  if (!index) return undefined;
  const n = Number(index);
  return n <= 0xffffffff && String(n).padStart(8, "0") === index ? n : undefined;
}

export function applyReview<T extends SampleRecord, C extends CatalogRecord<T>>(catalog: C, receipt: ReviewReceipt): C {
  const index = catalog.items.findIndex(item => item.sha ? item.sha === receipt.sha : item.rel_path === receipt.rel_path);
  if (index < 0) return catalog;
  const previous = catalog.items[index];
  const observed = revisionIndex(previous.revision);
  const saved = revisionIndex(receipt.revision);
  // A scan may include a higher revision written elsewhere during the scan.
  // Never let our earlier save receipt replace that newer disk observation.
  if (observed !== undefined && saved !== undefined && observed > saved) return catalog;
  const classes = [...new Set(receipt.classes)].sort((a,b) => a-b);
  const before = new Set(previous.reviewed ? previous.classes : []);
  const after = new Set(classes);
  const counts = Array.from({ length: 11 }, (_, id) =>
    (catalog.counts[id] ?? 0) - Number(before.has(id)) + Number(after.has(id)));
  const items = [...catalog.items];
  items[index] = { ...previous, sha: receipt.sha, reviewed: true, classes, revision: receipt.revision };
  const change = Number(!previous.reviewed);
  return { ...catalog, items, counts, reviewed: catalog.reviewed + change, pending: catalog.pending - change,
    missing: counts.flatMap((n, id) => n === 0 ? [id] : []) };
}

export function filterSamples<T extends SampleRecord>(
  list: T[], date: string, classId: number | null, state: ReviewState, retain = "",
): T[] {
  return list.filter(item => (retain !== "" && item.rel_path === retain) || ((!date || item.date === date || item.dates?.includes(date))
    && (classId === null || item.classes.includes(classId))
    && (state === "any" || item.reviewed === (state === "reviewed"))));
}

export function nextPending<T extends SampleRecord>(list: T[], current: string): T | undefined {
  const at = list.findIndex(item => item.rel_path === current);
  return list.slice(at + 1).find(item => !item.reviewed)
    ?? list.slice(0, Math.max(at, 0)).find(item => !item.reviewed);
}

export type Draft = { rows: LabelRow[]; negative: boolean };
export type History = { past: Draft[]; present: Draft; future: Draft[] };
export const history = (present: Draft): History => ({ past: [], present, future: [] });

export function record(state: History, present: Draft): History {
  if (JSON.stringify(state.present) === JSON.stringify(present)) return state;
  return { past: [...state.past.slice(-39), state.present], present, future: [] };
}

export function undo(state: History): History {
  const present = state.past.at(-1);
  return present ? { past: state.past.slice(0, -1), present, future: [state.present, ...state.future] } : state;
}

export function redo(state: History): History {
  const [present, ...future] = state.future;
  return present ? { past: [...state.past, state.present], present, future } : state;
}

export const draftKey = (sha: string, revision: string | null) => "yolo11:draft:" + sha + ":" + (revision ?? "new");

export function decodeDraft(text: string): Draft {
  const value: unknown = JSON.parse(text);
  if (!value || typeof value !== "object" || Array.isArray(value)
    || !("rows" in value) || !("negative" in value) || typeof value.negative !== "boolean") throw Error("本地草稿无效");
  const rows = validateRows(value.rows);
  if (value.negative && rows.length) throw Error("本地负样本草稿包含标注框");
  return { rows, negative: value.negative };
}

function intersection(a: number[], b: number[]) {
  const span = (i: number) => Math.max(0, Math.min(a[i]+a[i+2]/2,b[i]+b[i+2]/2)
    - Math.max(a[i]-a[i+2]/2,b[i]-b[i+2]/2));
  const area = span(1)*span(2);
  return area / Math.max(1e-9, a[3]*a[4]+b[3]*b[4]-area);
}

// One-to-one class-aware matching. Counts are only error metrics against a saved review.
export function differences(reference: number[][], proposed: number[][]) {
  const rest = [...reference];
  const extra = proposed.filter(p => {
    let score = 0.5, best = -1;
    rest.forEach((r, i) => {
      const iou = intersection(r, p);
      if (r[0] === p[0] && iou >= score) { best = i; score = iou; }
    });
    if (best < 0) return true;
    rest.splice(best, 1);
    return false;
  });
  return { extra, missing: rest };
}

export function mergeProposals(rows: LabelRow[], proposals: number[][]) {
  const merged = [...rows];
  for (const p of proposals) {
    if (merged.some(r => r[0] === p[0] && intersection(r, p) >= 0.5)) continue;
    merged.push(validateRows([p.slice(0, 5)])[0]);
  }
  return validateRows(merged);
}

export function captureTips(samples: { classes: number[] }[]) {
  const seen = new Set(samples.flatMap(s => s.classes));
  return [
    { ids: [4], tip: "联赛物品 · 2×、3×、4× 同屏，或列表滚动后高亮不同物品" },
    { ids: [1,2,5,6], tip: "弹窗 · 单个 OK、双按钮焦点切换、连续奖励，画面稳定后再拍" },
    { ids: [7,8], tip: "每周活动 · 对阵 AI 和对阵玩家列表，保留已领取与未领取的卡片" },
    { ids: [9,10], tip: "加载与过场 · 转圈加载动画和赛前/赛中跳过提示" },
    { ids: [3,0], tip: "菜单与球员 · 主菜单和球员列表，保留完整画面" },
  ].filter(group => group.ids.some(id => !seen.has(id))).map(group => group.tip);
}
