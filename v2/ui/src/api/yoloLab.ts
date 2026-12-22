import { call, callTimed } from "./core";
import type { ReviewReceipt } from "../pages/yoloLabels";

export type Sample = {
  rel_path: string;
  width: number;
  height: number;
  date: string;
  dates?: string[];
  sha?: string;
  styles?: string[];
  assisted?: boolean;
  reviewed: boolean;
  classes: number[];
  revision: string | null;
};
export type Catalog = {
  paused?: boolean;
  items: Sample[];
  counts: number[];
  pending: number;
  reviewed: number;
  total: number;
  missing: number[];
  skipped?: number;
  review_errors?: number;
};
export type Frame = {
  auto?: Prediction | null;
  sha: string;
  image: string;
  text: string;
  reviewed: boolean;
  classes: string[];
  revision: string | null;
  history_count: number;
};
export type Prediction = { spec?: string; styles?: string[]; low_detail?: boolean; baseline?: number[][]; suggestions: number[][] };

const request = (action: string, rel = "", digest = "") => ({
  action, rel, digest, rows: [], negative: false, revision: null,
});

type CatalogScan = {
  work: Promise<Catalog>;
  receipts: Map<string, ReviewReceipt>;
};
let pendingCatalog: CatalogScan | undefined;
export async function listCaptures() {
  // A timeout or navigation never releases the physical scan early.
  if (!pendingCatalog) {
    const scan: CatalogScan = {
      receipts: new Map(),
      work: call<Catalog>("yolo_review", request("catalog")).finally(() => {
        if (pendingCatalog === scan) pendingCatalog = undefined;
      }),
    };
    pendingCatalog = scan;
  }
  const scan = pendingCatalog;
  let timer: number | undefined;
  try {
    const catalog = await Promise.race([
      scan.work,
      new Promise<never>((_, reject) => {
        timer = window.setTimeout(() => reject(Error("读取采样超过 120 秒，原扫描仍在后台完成。稍后可点刷新查看。")), 120000);
      }),
    ]);
    return { catalog, receipts: [...scan.receipts.values()] };
  } finally {
    if (timer !== undefined) window.clearTimeout(timer);
  }
}

export function readCapture(rel: string) {
  return call<Frame>("yolo_review", request("read", rel));
}

export function verifyCandidate(rel: string, digest: string) {
  return callTimed<Prediction>("yolo_review", 60000, request("verify", rel, digest));
}

export async function saveReview(
  rel: string, digest: string, rows: number[][], negative: boolean, revision: string | null,
) {
  const result = await call<{ saved: boolean; revision?: string; history_count?: number }>("yolo_review", {
    action: revision ? "revise" : "save", rel, digest, rows, negative, revision,
  });
  if (result.saved) {
    pendingCatalog?.receipts.set(digest, {
      rel_path: rel, sha: digest, revision: result.revision ?? null, classes: rows.map(row => row[0]),
    });
  }
  return result;
}

export function assistBatch(items: Sample[]) {
  return call<{stats:number[]; errors:string[]}>("yolo_assist", {
    items: items.map(i => [i.rel_path, i.sha]),
  });
}

export function previousLabels(rel:string, digest:string, version:number) {
  return call<{text:string}>("yolo_review", {
    ...request("previous",rel,digest), revision:String(version),
  });
}

export function pauseAssist(paused:boolean) {
  return call<{paused:boolean}>("yolo_review", request(paused ? "pause" : "resume"));
}
