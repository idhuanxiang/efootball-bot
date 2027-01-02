import { readFile } from "node:fs/promises";
import { test } from "node:test";
import assert from "node:assert/strict";
import { transformWithOxc } from "vite";

const source = await readFile(new URL("../src/dwmPreviewControl.ts", import.meta.url), "utf8");
const { code } = await transformWithOxc(source, "fixture.ts");
const {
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
