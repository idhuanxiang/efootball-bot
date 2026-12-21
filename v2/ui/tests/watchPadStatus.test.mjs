import assert from "node:assert/strict";
import { test } from "node:test";
import { watchPadStatus } from "../src/watchPadStatus.ts";

const ready = { game_running: true, game_window_mode: "窗口模式", backend: "XInputProxy", proxy_loaded: true };
const settle = () => new Promise(resolve => setImmediate(resolve));

test("delayed Steam window and proxy are refreshed until ready", async t => {
  t.mock.timers.enable({ apis: ["setTimeout"] });
  const steps = [{ game_running: false }, { ...ready, proxy_loaded: false }, ready];
  const seen = [];
  watchPadStatus(async () => steps.shift(), s => seen.push(s), true);
  await settle();
  for (let i = 0; i < 3; i++) {
    t.mock.timers.tick(3000);
    await settle();
  }
  assert.equal(seen.length, 3);
  assert.equal(seen.at(-1), ready);
});

test("an obsolete response cannot overwrite a newer check", async () => {
  const seen = [];
  const cancel = watchPadStatus(async () => ready, s => seen.push(s), true);
  cancel();
  await settle();
  assert.deepEqual(seen, []);
});

test("failed probes stop after one minute, manual checks run once", async t => {
  t.mock.timers.enable({ apis: ["setTimeout"] });
  for (const launching of [false, true]) {
    const seen = [];
    watchPadStatus(async () => { throw Error("offline"); }, s => seen.push(s), launching);
    await settle();
    for (let i = 0; i < 22; i++) {
      t.mock.timers.tick(3000);
      await settle();
    }
    assert.equal(seen.length, launching ? 21 : 1);
    assert.equal(seen.at(-1), null);
  }
});
