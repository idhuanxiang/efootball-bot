import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { test } from "node:test";
import { transformWithOxc } from "vite";

const helpersSrc = await readFile(new URL("../src/pages/settings/helpers.ts", import.meta.url), "utf8");
const hotkeySrc = await readFile(new URL("../src/utils/hotkeyDisplay.ts", import.meta.url), "utf8");

test("settings SCHEMA_DEFAULTS match Rust defaults and omit removed features", () => {
  assert.match(helpersSrc, /ResumeModifiers:\s*6\b/);
  assert.match(helpersSrc, /Port:\s*18321\b/);
  assert.doesNotMatch(helpersSrc, /VirtualDisplayPark/);
  assert.doesNotMatch(helpersSrc, /TeachingEnabled/);
  assert.doesNotMatch(helpersSrc, /TeachingSimilarity/);
});

test("shared hotkeyDisplay utility formats keyboard and mouse shortcuts consistently", async () => {
  const { code } = await transformWithOxc(hotkeySrc, "hotkeyDisplay.ts");
  const mod = await import(`data:text/javascript;base64,${Buffer.from(code).toString("base64")}`);
  assert.equal(mod.keyName(0x54), "T");
  assert.equal(mod.keyName(0x78), "F9");
  assert.equal(mod.hotkeySpecDisplay(0x54, 2, false), "Ctrl+T");
  assert.equal(mod.hotkeySpecDisplay(0x54, 6, false), "Ctrl+Shift+T");
  assert.equal(mod.hotkeySpecDisplay(5, 0, true), "鼠标侧键1");
});
