import { readFile } from "node:fs/promises";
import { test } from "node:test";
import assert from "node:assert/strict";
import { transformWithOxc } from "vite";

const source = await readFile(new URL("../src/pages/yoloLabels.ts", import.meta.url), "utf8");
const { code } = await transformWithOxc(source, "labels.ts");
const {
  box, parse, moveBox, resizeBox, filterSamples, nextPending, history,
  record, undo, redo, draftKey, decodeDraft,
} = await import("data:text/javascript;base64," + Buffer.from(code).toString("base64"));

test("forward and reverse drags use the same normalized box, clipped to the image", () => {
  const expected = [15, .5, .5, 1, .5];
  assert.deepEqual(box(15, [1,.75], [0,.25]), expected);
  assert.deepEqual(box(15, [-1,.25], [2,.75]), expected);
  assert.deepEqual(parse(expected.join(" ")), [expected]);
});

test("legacy proposals and extended reviews share the same five columns", () => {
  assert.deepEqual(parse(""), []);
  assert.equal(parse("0 .5 .5 1 1\r\n15 .5 .5 .2 .2\n").length, 2);
  for (const value of [
    "16 0 0 1 1", "4.5 0 0 1 1", "2 NaN .5 .2 .2",
    "2 .5 .5 .2 .2 .9", "1 0 0 1 1", "1 .5 .5 0 0",
  ]) assert.throws(() => parse(value));
});

test("selected boxes can be moved and resized without escaping the frame", () => {
  const row = [9, .5, .5, .5, .5];
  assert.deepEqual(moveBox(row, 1, -1), [9, .75, .25, .5, .5]);
  assert.deepEqual(resizeBox(row, "nw", [-1, 0]), [9, .375, .375, .75, .75]);
  assert.deepEqual(resizeBox(row, "se", [1, 3]), [9, .625, .625, .75, .75]);
  const tiny = resizeBox(row, "nw", [.9, .9]);
  assert.ok(tiny[3] > 0 && tiny[4] > 0, "handles cannot invert");
  assert.deepEqual(row, [9, .5, .5, .5, .5], "editing a copy does not mutate the previous revision");
});

test("date, class and status filters compose, and next pending wraps without self selection", () => {
  const files = [
    { rel_path: "one", date: "20261222", reviewed:false, classes:[1,9] },
    { rel_path: "two", date: "20261222", reviewed:true, classes:[9] },
    { rel_path: "three", date: "20261221", reviewed:false, classes:[15] },
  ];
  assert.deepEqual(filterSamples(files, "20261222", 9, "reviewed").map(f => f.rel_path), ["two"]);
  assert.deepEqual(filterSamples(files, "", null, "pending").map(f => f.rel_path), ["one", "three"]);
  assert.equal(nextPending(files, "one").rel_path, "three");
  assert.equal(nextPending(files, "three").rel_path, "one");
  assert.equal(nextPending(files.slice(0,1), "one"), undefined);
  assert.equal(nextPending(files, "").rel_path, "one");
});

test("undo/redo preserves negatives, drops redo after a new edit, and suppresses no-op edits", () => {
  const initial = history({ rows: [], negative: false });
  const negative = record(initial, { rows: [], negative: true });
  const positive = record(negative, { rows: [[15,.5,.5,.5,.5]], negative: false });
  assert.equal(undo(positive).present.negative, true);
  assert.equal(redo(undo(positive)).present.negative, false);
  assert.strictEqual(record(positive, positive.present), positive);
  assert.deepEqual(record(undo(positive), initial.present).future, []);
});

test("drafts keep explicit negatives and are scoped to the verified source and revision", () => {
  assert.notEqual(draftKey("image", null), draftKey("image", "rev1"));
  assert.notEqual(draftKey("image", "rev1"), draftKey("image", "rev2"));
  assert.notEqual(draftKey("image", "rev1"), draftKey("other", "rev1"));
  assert.deepEqual(decodeDraft('{"rows":[],"negative":true}'), { rows: [], negative: true });
  assert.throws(() => decodeDraft('{"rows":[[9,.5,.5,.5,.5]],"negative":true}'.replaceAll(".5","0.5")));
});
