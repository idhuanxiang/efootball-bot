import { readFile } from "node:fs/promises";
import { test } from "node:test";
import assert from "node:assert/strict";
import ts from "typescript";

const source = await readFile(new URL("../src/actionLabels.ts", import.meta.url), "utf8");
const { outputText } = ts.transpileModule(source, { compilerOptions: { module: ts.ModuleKind.ESNext } });
const { formatRunBarAction, formatLastAction } = await import(
  `data:text/javascript;base64,${Buffer.from(outputText).toString("base64")}`
);

test("title bar displays input actions without the internal wait duration", () => {
  assert.equal(formatRunBarAction("DpadRight"), "方向键右");
  assert.equal(formatRunBarAction("WaitAfter(Confirm, 100)"), "确认（A）");
  assert.equal(formatRunBarAction("WaitAfter(Back, 500)"), "返回（B）");
  for (const value of [undefined, null, "Wait(100)", "Nothing", "WaitAfter(Nothing, 100)", "unknown"]) {
    assert.equal(formatRunBarAction(value), "");
  }
});

test("the full action description is unchanged outside the title bar", () => {
  assert.equal(formatLastAction("Wait(100)"), "等待 100 毫秒");
  assert.equal(formatLastAction("WaitAfter(Confirm, 100)"), "确认（A）（随后等待 100 毫秒）");
});
