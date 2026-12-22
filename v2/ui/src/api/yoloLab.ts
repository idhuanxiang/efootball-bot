import { call, callTimed } from "./core";

export type Sample = {
  rel_path: string;
  width: number;
  height: number;
  date: string;
  reviewed: boolean;
  classes: number[];
  revision: string | null;
};
export type Catalog = {
  items: Sample[];
  counts: number[];
  pending: number;
  reviewed: number;
  total: number;
  missing: number[];
  skipped?: number;
};
export type Frame = {
  sha: string;
  image: string;
  text: string;
  reviewed: boolean;
  classes: string[];
  revision: string | null;
  history_count: number;
};
export type Prediction = { spec: string; suggestions: number[][] };

const request = (action: string, rel = "", digest = "") => ({
  action, rel, digest, rows: [], negative: false, revision: null,
});

let pendingCatalog: Promise<Catalog> | undefined;
export async function listCaptures() {
  // Closing the tab or timing out doesn't cancel Rust's directory scan.
  // All callers wait on the same physical request until it really settles.
  pendingCatalog ??= call<Catalog>("yolo_review", request("catalog"))
    .finally(() => { pendingCatalog = undefined; });
  let timer: number | undefined;
  try {
    return await Promise.race([
      pendingCatalog,
      new Promise<never>((_, reject) => {
        timer = window.setTimeout(() => reject(Error("读取采样超过 120 秒，原扫描仍在后台完成。稍后可点刷新查看。")), 120000);
      }),
    ]);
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

export function saveReview(
  rel: string, digest: string, rows: number[][], negative: boolean, revision: string | null,
) {
  return call<{ saved: boolean; revision?: string; history_count?: number }>("yolo_review", {
    action: revision ? "revise" : "save", rel, digest, rows, negative, revision,
  });
}
