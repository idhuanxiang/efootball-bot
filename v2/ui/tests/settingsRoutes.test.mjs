import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { test } from "node:test";
import { ROW_TAB, mergeDirty } from "../src/pages/settings/helpers.ts";

test("controller and recognition rows remain reachable without a search", async () => {
  for (const [file, tab] of [["controller", "pad"], ["recognition", "capture"]]) {
    const src = await readFile(new URL("../src/pages/settings/" + file + ".tsx", import.meta.url), "utf8");
    const ids = [...src.matchAll(/^\s*id: "([^"]+)"/gm)].flatMap(([,id]) =>
      id === "inference-" ? ["inference-Ep", "inference-OcrEp"] : [id]);
    assert.ok(ids.includes(tab === "pad" ? "pad-human-pacing" : "inference-recheck"));
    for (const id of ids) assert.equal(ROW_TAB[id], tab, id);
  }
});

test("controller tab retains the pacing toggle after saving and reopening", async () => {
  const { createServer } = await import("vite");
  const server = await createServer({
    configFile: false, server: { middlewareMode: true, hmr: false },
    optimizeDeps: { noDiscovery: true }, oxc: { jsx: { runtime: "automatic" } },
  });
  try {
    const { controllerRows } = await server.ssrLoadModule("/src/pages/settings/controller.tsx");
    const row = () => controllerRows({}).filter(r => ROW_TAB[r.id] === "pad")
      .find(r => r.id === "pad-human-pacing");
    let saved = { Timing: { HumanJitterMs: 90 } };
    for (const enabled of [false, true]) {
      const draft = structuredClone(saved);
      const control = row().render(draft, apply => apply(draft));
      assert.equal(control.props.checked, !enabled);
      control.props.onChange(enabled);
      saved = JSON.parse(JSON.stringify(mergeDirty(structuredClone(saved), saved, draft)));
      assert.equal(row().render(saved, () => {}).props.checked, enabled);
      assert.equal(saved.Timing.HumanJitterMs, 90);
    }
  } finally {
    await server.close();
  }
});
