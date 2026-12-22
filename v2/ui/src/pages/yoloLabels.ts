export type LabelRow = [number, number, number, number, number];
export type Point = [number, number];
export type ReviewState = "any" | "pending" | "reviewed";
export type SampleRecord = { rel_path: string; date: string; reviewed: boolean; classes: number[] };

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

export function parse(text: string): LabelRow[] {
  return text.trim().split(/\r?\n/).filter(line => line.trim()).map(line => {
    const row = line.trim().split(/\s+/).map(Number);
    const [id, x, y, w, h] = row;
    if (row.length !== 5 || !row.every(Number.isFinite) || !Number.isInteger(id)
      || id < 0 || id >= 16 || w < 0.00001 || h < 0.00001
      || x - w / 2 < -0.000001 || y - h / 2 < -0.000001
      || x + w / 2 > 1.000001 || y + h / 2 > 1.000001) {
      throw Error("原标注类别或边界无效，请先核对同名 txt；可从空白草稿重新标注。");
    }
    return row as LabelRow;
  });
}

export function filterSamples<T extends SampleRecord>(
  list: T[], date: string, classId: number | null, state: ReviewState,
): T[] {
  return list.filter(item => (!date || item.date === date)
    && (classId === null || item.classes.includes(classId))
    && (state === "any" || item.reviewed === (state === "reviewed")));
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

export const draftKey = (sha: string, revision: string | null) => "yolo16:draft:" + sha + ":" + (revision ?? "new");

export function decodeDraft(text: string): Draft {
  const { rows, negative } = JSON.parse(text);
  if (!Array.isArray(rows) || rows.length > 300 || typeof negative !== "boolean"
    || (negative && rows.length !== 0) || rows.some(row => !Array.isArray(row))) throw Error("本地草稿无效");
  return { rows: parse(rows.map(row => row.join(" ")).join("\n")), negative };
}
