import { readFile } from "node:fs/promises";
import { test } from "node:test";
import assert from "node:assert/strict";
import { transformWithOxc } from "vite";

const source = await readFile(new URL("../src/pages/yoloLabels.ts", import.meta.url), "utf8");
const { code } = await transformWithOxc(source, "labels.ts");
const {
  captureTips, box, parse, moveBox, resizeBox, filterSamples, nextPending, history,
  differences, mergeProposals, record, undo, redo, draftKey, decodeDraft, applyReview,
} = await import("data:text/javascript;base64," + Buffer.from(code).toString("base64"));

test("forward and reverse drags use the same normalized box, clipped to the image", () => {
  const expected = [10, .5, .5, 1, .5];
  assert.deepEqual(box(10, [1,.75], [0,.25]), expected);
  assert.deepEqual(box(10, [-1,.25], [2,.75]), expected);
  assert.deepEqual(parse(expected.join(" ")), [expected]);
});

test("legacy proposals and extended reviews share the same five columns", () => {
  assert.deepEqual(parse(""), []);
  assert.equal(parse("0 .5 .5 1 1\r\n10 .5 .5 .2 .2\n").length, 2);
  for (const value of [
    "11 0 0 1 1", "4.5 0 0 1 1", "2 NaN .5 .2 .2",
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
    { rel_path: "three", date: "20261221", reviewed:false, classes:[10] },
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
  const positive = record(negative, { rows: [[10,.5,.5,.5,.5]], negative: false });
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

test("legacy text refuses duplicates and malformed numbers, preserving valid normalized rows", () => {
  assert.throws(() => parse("9 .5 .5 .2 .2\n9 0.500 .50 2e-1 .20"), /重复/);
  assert.throws(() => parse("9 0x1 .5 .4 .2"));
  assert.throws(() => parse("1.0 .5 .5 .4 .2"));
  assert.throws(() => parse("9 .95 .5 .4 .2"));
  assert.doesNotThrow(() => parse("9 .5 5E-1 .4 .2\n10 .5 .5 .4 .2"));
});

test("drafts reject repeated labels, strings, booleans, nested objects and invalid top-level shapes", () => {
  const valid = [9,.5,.5,.4,.2];
  for (const malformed of [
    JSON.stringify({rows:[valid,valid],negative:false}), "null", "[]",
    '{"rows":[[9,"0.5",0.5,0.4,0.2]],"negative":false}',
    '{"rows":[[9,true,0.5,0.4,0.2]],"negative":false}',
    '{"rows":[[9,{},0.5,0.4,0.2]],"negative":false}',
    '{"rows":[[9,0.9,0.5,0.4,0.2]],"negative":false}',
  ]) assert.throws(() => decodeDraft(malformed));
  assert.deepEqual(decodeDraft(JSON.stringify({rows:[valid],negative:false})), {rows:[valid],negative:false});
});

test("save updates the one SHA record, metrics and unique classes; revisions do not decrement pending", () => {
  const a = {rel_path:"captures/day/a",sha:"a",date:"d1",dates:["d1","d0"],reviewed:false,classes:[9],revision:null};
  const b = {rel_path:"captures/day/b",sha:"b",date:"d0",reviewed:false,classes:[],revision:null};
  const original = {items:[a,b], reviewed:0, pending:2, total:2, counts:Array(11).fill(0), missing:Array.from({length:11},(_,i)=>i)};
  const saved = applyReview(original, {rel_path:"yolo11/archive/a",sha:"a",revision:"v1",classes:[9,9,10]});
  assert.deepEqual(saved.items.map(i=>i.rel_path), [a.rel_path,b.rel_path]);
  assert.equal(saved.items[0].revision,"v1");
  assert.equal(saved.counts[9],1);
  assert.equal(saved.counts[10],1);
  assert.deepEqual([saved.reviewed,saved.pending,saved.total], [1,1,2]);
  assert.equal(original.items[0].reviewed,false);
  assert.deepEqual(filterSamples(saved.items,"d0",9,"reviewed").map(i=>i.sha), ["a"]);
  const pinned = filterSamples(saved.items,"",null,"pending",a.rel_path);
  assert.deepEqual(pinned.map(i=>i.sha), ["a","b"]);
  assert.equal(nextPending(pinned,a.rel_path).sha,"b");
  assert.deepEqual(filterSamples(saved.items,"",null,"pending").map(i=>i.sha), ["b"]);
  const revised = applyReview(saved,{rel_path:a.rel_path,sha:"a",revision:"v2",classes:[]});
  assert.deepEqual([revised.reviewed,revised.pending,revised.total], [1,1,2]);
  assert.equal(revised.counts[9],0);
  assert.ok(revised.missing.includes(10));
});
test("a real higher revision from disk wins over an older in-flight save receipt", () => {
  const rev = (version, digit) => String(version).padStart(8, "0") + "-" + digit.repeat(64);
  const path = "captures/day/a";
  const record = { rel_path:path, sha:"a", date:"d1", reviewed:true, classes:[10], revision:rev(2,"a") };
  const counts = Array(11).fill(0);
  counts[10] = 1;
  const catalog = { items:[record], counts, reviewed:1, pending:0, missing:counts.flatMap((n,i)=>n?[]:[i]) };
  const older = { rel_path:path, sha:"a", revision:rev(1,"b"), classes:[9] };
  assert.strictEqual(applyReview(catalog,older),catalog);
  const newer = applyReview(catalog,{...older,revision:rev(3,"c")});
  assert.equal(newer.items[0].revision, rev(3,"c"));
  assert.equal(newer.counts[9],1);
  assert.equal(newer.counts[10],0);
  assert.equal(applyReview(catalog,{...older,revision:"mock"}).items[0].revision,"mock");
});
test("match once per class and preserve edited focus",()=>{
  const focus=[6,.5,.5,.3,.1];
  const button=[2,.5,.5,.3,.1,.9];
  const rows=mergeProposals([focus],[button,button,[6,...focus.slice(1),.7]]);
  assert.deepEqual(rows,[focus,button.slice(0,5)]);
  assert.deepEqual(differences(rows,[button,button]),{extra:[button],missing:[focus]});
  assert.deepEqual(mergeProposals([],[]),[]);
});

test("collection hints cover missing views across the 11-class contract", () => {
  assert.match(captureTips([])[0], /联赛物品/);
  assert.match(captureTips([{ classes: [4,1,2,5,6] }])[0], /每周活动/);
  assert.match(captureTips([{ classes: [4,1,2,5,6,7,8,9] }])[0], /加载与过场/);
  assert.deepEqual(captureTips([{classes:Array.from({length:11},(_,i)=>i)}]), []);
});
