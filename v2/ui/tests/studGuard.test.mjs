import assert from "node:assert/strict";
import {test} from "node:test";
import {readFile} from "node:fs/promises";
import {transformWithOxc} from "vite";
const source=await readFile(new URL("../src/studGuard.ts",import.meta.url),"utf8");
const {code}=await transformWithOxc(source,"fixture.ts");
const {studGuardBlockReason,studGuardChoiceAllowed,studGuardChoiceText,sameStudGuardSummary,validStudGuardSummary,applyStudGuardReview} =
  await import("data:text/javascript;base64,"+Buffer.from(code).toString("base64"));
const batch={mode:"intlstud",pending:null,gk_left:2,outfield_left:8,train_remaining:10,trained:5,review_token:"opaque-account-batch-token"};
test("no startup while record is unreadable, pending, invalid, busy, or has mismatched mode",()=>{
  assert.ok(studGuardBlockReason(null,batch.mode,false));
  assert.ok(studGuardBlockReason({error:"当前账号无法核实"},batch.mode,false));
  assert.ok(studGuardBlockReason({summary:batch},"intlstudtrain",false));
  assert.ok(studGuardBlockReason({summary:batch},batch.mode,true));
  assert.ok(studGuardBlockReason({summary:{...batch,pending:"train"}},batch.mode,false));
  assert.ok(studGuardBlockReason({summary:{...batch,pending:"unknown"}},batch.mode,false));
  assert.ok(studGuardBlockReason({summary:{...batch,gk_left:-1}},batch.mode,false));
  assert.ok(studGuardBlockReason({summary:{...batch,review_token:""}},batch.mode,false));
  assert.equal(studGuardBlockReason({summary:batch},batch.mode,false),null);
  assert.equal(studGuardBlockReason({summary:null},batch.mode,false),null);
});
test("only explicit reconciliation of a known pending transaction is allowed; discard needs a reconciled batch",()=>{
  for (const pending of ["buy_gk","buy_outfield","train"]) {
    const s={...batch,pending};
    assert.ok(studGuardChoiceAllowed(s,"confirmed"));
    assert.ok(studGuardChoiceAllowed(s,"not_completed"));
    assert.equal(studGuardChoiceAllowed(s,"discard"),false);
    assert.match(studGuardChoiceText(s,"confirmed").detail,/仅当亲自核对.*实际已完成/);
    assert.match(studGuardChoiceText(s,"not_completed").detail,/仅当亲自核对.*实际未完成/);
  }
  assert.equal(studGuardChoiceAllowed(batch,"confirmed"),false);
  assert.equal(studGuardChoiceAllowed(batch,"not_completed"),false);
  assert.ok(studGuardChoiceAllowed(batch,"discard"));
  assert.match(studGuardChoiceText(batch,"discard").detail,/不会.*自动开始新批次/);
  assert.equal(studGuardChoiceAllowed(null,"discard"),false);
});
test("a changed batch or opaque review token cannot reuse a user's confirmation",()=>{
  assert.ok(sameStudGuardSummary(batch,{...batch}));
  assert.ok(sameStudGuardSummary(null,null));
  for (const patch of [{review_token:"different-account"},{pending:"train"},{trained:6},{mode:"intlstudbuy"},{gk_left:1},{train_remaining:9},{outfield_left:7}]) {
    assert.equal(sameStudGuardSummary(batch,{...batch,...patch}),false);
  }
  assert.equal(validStudGuardSummary({...batch,review_token:undefined}),false);
});
test("second confirmation passes exactly the reviewed token, with no mutation after a readback mismatch or session change",async()=>{
  const calls=[];
  const pending={...batch,pending:"train"};
  const api={read:async()=>pending,reconcile:async(...args)=>{calls.push(["reconcile",...args]);return {ok:true,message:"local"};},
    discard:async(...args)=>{calls.push(["discard",...args]);return {ok:true,message:"local"};}};
  assert.equal((await applyStudGuardReview(pending,"confirmed",api,()=>true)).type,"applied");
  assert.deepEqual(calls,[["reconcile",true,pending.review_token]]);
  calls.length=0;
  assert.equal((await applyStudGuardReview(pending,"not_completed",api,()=>true)).type,"applied");
  assert.deepEqual(calls,[["reconcile",false,pending.review_token]]);
  calls.length=0;
  assert.equal((await applyStudGuardReview(pending,"discard",api,()=>true)).type,"cancelled");
  assert.equal((await applyStudGuardReview(pending,"confirmed",{...api,read:async()=>({...pending,review_token:"new-account-token"})},()=>true)).type,"changed");
  let still=true;
  assert.equal((await applyStudGuardReview(pending,"confirmed",{...api,read:async()=>{still=false;return pending;}},()=>still)).type,"cancelled");
  assert.deepEqual(calls,[]);
  assert.equal((await applyStudGuardReview(batch,"discard",{...api,read:async()=>batch},()=>true)).type,"applied");
  assert.deepEqual(calls,[["discard",batch.review_token]]);
});
