import { readFile } from "node:fs/promises";
import { test } from "node:test";
import assert from "node:assert/strict";
import { transformWithOxc } from "vite";

const source = await readFile(new URL("../src/dwmPreviewControl.ts", import.meta.url), "utf8");
const { code } = await transformWithOxc(source, "fixture.ts");
const {
  acquireMainDwmPreviewOverlay,
  isMainDwmPreviewSuspended,
  setMainDwmPreviewSuspended,
  subscribeMainDwmPreviewSuspend,
} = await import(`data:text/javascript;base64,${Buffer.from(code).toString("base64")}`);

test("main DWM preview suspension tracks state, deduplicates notifications, and unsubscribes cleanly", () => {
  const seen = [];
  const off = subscribeMainDwmPreviewSuspend((next) => seen.push(next));

  assert.equal(isMainDwmPreviewSuspended(), false);
  setMainDwmPreviewSuspended(false);
  assert.deepEqual(seen, []);

  setMainDwmPreviewSuspended(true);
  setMainDwmPreviewSuspended(true);
  assert.equal(isMainDwmPreviewSuspended(), true);
  assert.deepEqual(seen, [true]);

  setMainDwmPreviewSuspended(false);
  assert.equal(isMainDwmPreviewSuspended(), false);
  assert.deepEqual(seen, [true, false]);

  off();
  setMainDwmPreviewSuspended(true);
  assert.deepEqual(seen, [true, false]);

  // Reset module-level state for hygiene
  setMainDwmPreviewSuspended(false);
});

test("overlay locks ref-count nested modals, ignore double-release, and combine with base suspend", () => {
  const seen = [];
  const off = subscribeMainDwmPreviewSuspend((next) => seen.push(next));

  const releaseA = acquireMainDwmPreviewOverlay();
  assert.equal(isMainDwmPreviewSuspended(), true);
  const releaseB = acquireMainDwmPreviewOverlay();
  assert.equal(isMainDwmPreviewSuspended(), true);
  assert.deepEqual(seen, [true]);

  releaseA();
  releaseA(); // idempotent double release must not unlock B
  assert.equal(isMainDwmPreviewSuspended(), true);
  assert.deepEqual(seen, [true]);

  setMainDwmPreviewSuspended(true);
  releaseB();
  assert.equal(isMainDwmPreviewSuspended(), true);
  assert.deepEqual(seen, [true]);

  setMainDwmPreviewSuspended(false);
  assert.equal(isMainDwmPreviewSuspended(), false);
  assert.deepEqual(seen, [true, false]);

  off();
});
