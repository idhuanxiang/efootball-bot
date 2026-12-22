import test from "node:test";
import assert from "node:assert/strict";
import { createServer } from "vite";

const server = await createServer({
  server: { middlewareMode: true },
  appType: "custom",
  logLevel: "silent",
});
const { startVisibilityInterval } = await server.ssrLoadModule("/src/visibilityInterval.ts");
test.after(() => server.close());

function createMockEnv(initialHidden = false) {
  let hidden = initialHidden;
  const listeners = new Set();
  const intervals = new Map();
  let nextId = 1;
  const doc = {
    get hidden() {
      return hidden;
    },
    setHidden(value) {
      hidden = value;
    },
    addEventListener(type, fn) {
      if (type === "visibilitychange") listeners.add(fn);
    },
    removeEventListener(type, fn) {
      if (type === "visibilitychange") listeners.delete(fn);
    },
    emitVisibilityChange() {
      for (const fn of listeners) fn();
    },
    listenerCount() {
      return listeners.size;
    },
  };
  const timers = {
    setInterval(fn) {
      const id = nextId++;
      intervals.set(id, fn);
      return id;
    },
    clearInterval(id) {
      intervals.delete(id);
    },
  };
  const tick = () => {
    for (const fn of intervals.values()) fn();
  };
  return { doc, timers, tick, activeIntervals: () => intervals.size };
}

test("suppresses polling while hidden and refreshes immediately when visible again", () => {
  const env = createMockEnv(true);
  let calls = 0;
  const stop = startVisibilityInterval(() => {
    calls += 1;
  }, 1000, { doc: env.doc, timers: env.timers });

  assert.equal(calls, 0);
  env.tick();
  assert.equal(calls, 0);

  env.doc.setHidden(false);
  env.doc.emitVisibilityChange();
  assert.equal(calls, 1);

  env.tick();
  assert.equal(calls, 2);

  env.doc.setHidden(true);
  env.tick();
  assert.equal(calls, 2);

  stop();
  assert.equal(env.activeIntervals(), 0);
  assert.equal(env.doc.listenerCount(), 0);
});

test("runs immediately when visible unless immediate is false", () => {
  const env = createMockEnv(false);
  let calls = 0;
  const stopA = startVisibilityInterval(() => {
    calls += 1;
  }, 1000, { doc: env.doc, timers: env.timers });
  assert.equal(calls, 1);
  stopA();

  const stopB = startVisibilityInterval(() => {
    calls += 1;
  }, 1000, { doc: env.doc, timers: env.timers, immediate: false });
  assert.equal(calls, 1);
  env.tick();
  assert.equal(calls, 2);
  stopB();
  stopB(); // idempotent dispose
  assert.equal(env.activeIntervals(), 0);
});
