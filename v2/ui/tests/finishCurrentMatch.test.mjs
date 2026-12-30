import { readFile } from "node:fs/promises";
import test from "node:test";
import assert from "node:assert/strict";
import { transformWithOxc } from "vite";

const source = await readFile(new URL("../src/finishCurrentMatch.ts", import.meta.url), "utf8");
const { code } = await transformWithOxc(source, "finishCurrentMatch.ts");
const { finishCurrentControl } = await import(`data:text/javascript;base64,${Buffer.from(code).toString("base64")}`);
const running = { running: true, active_scenario: "intl", paused: false };

test("match tasks keep the control visible across loading and match boundaries", () => {
  for (const mode of ["intl", "intlweekly", "intlladder"]) {
    const task = { ...running, active_scenario: mode };
    for (const id of [null, "one", undefined, "two", null]) {
      const control = finishCurrentControl({ ...task, match_id: id });
      assert.equal(control.label, "踢完这场停止");
      assert.equal(control.disabled, !id);
      if (!id) assert.match(control.title, /进行中的比赛/);
    }
    const pending = finishCurrentControl({ ...task, finish_current_pending: true });
    assert.equal(pending.label, "本场踢完后停止");
    assert.equal(pending.disabled, true);
  }
});

test("finish control never arms for another mode or during a state transition", () => {
  const active = { ...running, match_id: "one" };
  for (const change of [{ paused: true }, { pause_pending: false }, { pause_pending: true },
    { stop_pending: true }, { scenario_pending: "intlladder" }, { finish_current_pending: true }]) {
    assert.equal(finishCurrentControl({ ...active, ...change }).disabled, true);
  }
  for (const mode of ["intlstud", "intlstudtrain", "intlstudbuy", null]) {
    assert.equal(finishCurrentControl({ ...active, active_scenario: mode }), null);
  }
  assert.equal(finishCurrentControl({ ...active, running: false }), null);
  assert.equal(finishCurrentControl(null), null);
});
