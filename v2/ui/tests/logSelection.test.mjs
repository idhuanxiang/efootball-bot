import { readFile } from "node:fs/promises";
import { test } from "node:test";
import assert from "node:assert/strict";
import { transformWithOxc } from "vite";

const source = await readFile(new URL("../src/logSelection.ts", import.meta.url), "utf8");
const { code: outputText } = await transformWithOxc(source, "fixture.ts");
const { refreshedLog, afterLogDelete } = await import(`data:text/javascript;base64,${Buffer.from(outputText).toString("base64")}`);

test("refresh reloads a growing file and clears an empty list", () => {
  const old = { path: "A", size: 1 };
  const next = { ...old, size: 2 };
  assert.equal(refreshedLog([{path:"B"}, next], old), next);
  assert.equal(refreshedLog([], old), null);
});

test("a pending deletion keeps the user's new selection", () => {
  const a = { path: "A" }, b = { path: "B" }, c = { path: "C" };
  assert.equal(refreshedLog([b,c], afterLogDelete(c, a.path)), c);
  assert.equal(refreshedLog([b,c], afterLogDelete(a, a.path)), b);
});
