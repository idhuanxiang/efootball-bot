import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { test } from "node:test";
import { transformWithOxc } from "vite";

const source = await readFile(new URL("../src/pages/settings/padPresentation.ts", import.meta.url), "utf8");
const { code } = await transformWithOxc(source, "fixture.ts");
const { visiblePadStatus, viiperPresentation } = await import(
  `data:text/javascript;base64,${Buffer.from(code).toString("base64")}`
);

test("selecting a different input backend suppresses outdated responses", () => {
  const proxy = { backend: "XInputProxy", proxy_installed: true };
  const viiper = { backend: "Viiper", viiper_state: "on_demand" };
  assert.equal(visiblePadStatus("Viiper", proxy), null);
  assert.equal(visiblePadStatus("Viiper", viiper), viiper);
  assert.equal(visiblePadStatus("XInputProxy", viiper), null);
});

test("idle on-demand service is not an error and does not recommend driver reinstall", () => {
  assert.equal(viiperPresentation("on_demand").level, "info");
  assert.equal(viiperPresentation("ready").level, "success");
  for (const state of ["on_demand", "ready", "bundle_missing", "service_error", "unsupported", undefined]) {
    assert.equal(viiperPresentation(state).showDriverDownload, false, String(state));
  }
  assert.equal(viiperPresentation("driver_missing").showDriverDownload, true);
  assert.equal(viiperPresentation("service_error").level, "error");
  assert.equal(viiperPresentation("bundle_missing").level, "error");
});