import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { test } from "node:test";
import ts from "typescript";

const source = await readFile(new URL("../src/settingsJumpAndSave.ts", import.meta.url), "utf8");
const { outputText } = ts.transpileModule(source, { compilerOptions: { module: ts.ModuleKind.ESNext } });
const {
  resolveSearchJump,
  scrollBehaviorForMotion,
  decideAutosaveSuccessToast,
  AUTOSAVE_TOAST_COALESCE_MS,
} = await import(
  `data:text/javascript;base64,${Buffer.from(outputText).toString("base64")}`
);

const TAB_MAP = {
  hotkey: "anti",
  "idle-tap": "anti",
  "ocr-engine": "capture",
  "capture-mode": "capture",
};

test("resolveSearchJump targets single row, preserves multi-match choice, and blocks hidden rows", () => {
  // Single match -> jump to tab and highlight that row.
  assert.deepEqual(resolveSearchJump(["ocr-engine"], TAB_MAP, "capture"), {
    tab: "capture",
    rowId: "ocr-engine",
  });

  // Multiple matches -> jump to tab without forcing a single row highlight.
  assert.deepEqual(
    resolveSearchJump(["ocr-engine", "capture-mode"], TAB_MAP, "capture"),
    { tab: "capture", rowId: null },
  );

  // Hidden/filtered-out row -> never jumps to empty/wrong tab.
  assert.deepEqual(resolveSearchJump([], TAB_MAP, "capture"), {
    tab: null,
    rowId: null,
  });
});

test("scrollBehaviorForMotion uses auto when reduced motion is active", () => {
  assert.equal(scrollBehaviorForMotion("off"), "auto");
  assert.equal(scrollBehaviorForMotion("reduced"), "auto");
  assert.equal(scrollBehaviorForMotion("system", true), "auto");
  assert.equal(scrollBehaviorForMotion("system", false), "smooth");
  assert.equal(scrollBehaviorForMotion("on", true), "smooth");
});

test("decideAutosaveSuccessToast blocks toast while follow-up save is pending and coalesces rapid saves", () => {
  // Pending follow-up save in flight -> must NOT claim saved yet.
  const whilePending = decideAutosaveSuccessToast(true, null, 1000, false);
  assert.equal(whilePending.emitSuccessToast, false);
  assert.equal(whilePending.nextLastSuccessAt, null);

  // Final save settles -> emits toast.
  const settled = decideAutosaveSuccessToast(false, null, 1200, false);
  assert.equal(settled.emitSuccessToast, true);
  assert.equal(settled.nextLastSuccessAt, 1200);

  // Rapid second save within coalesce window -> suppressed.
  const rapid = decideAutosaveSuccessToast(false, 1200, 1200 + AUTOSAVE_TOAST_COALESCE_MS - 100, false);
  assert.equal(rapid.emitSuccessToast, false);

  // Save after coalesce window -> emits toast again.
  const later = decideAutosaveSuccessToast(false, 1200, 1200 + AUTOSAVE_TOAST_COALESCE_MS + 100, false);
  assert.equal(later.emitSuccessToast, true);
});
