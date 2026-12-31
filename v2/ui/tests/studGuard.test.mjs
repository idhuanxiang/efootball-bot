import assert from "node:assert/strict";
import {test} from "node:test";
import {readFile} from "node:fs/promises";
import {transformWithOxc} from "vite";
const source=await readFile(new URL("../src/studGuard.ts",import.meta.url),"utf8");
const {code}=await transformWithOxc(source,"fixture.ts");
const {studGuardBlockReason,studGuardPanelAction,studGuardChoiceAllowed,studGuardChoiceText,sameStudGuardSummary,validStudGuardSummary,validStudGuardReview,sameStudGuardReview,applyStudGuardReview} =
  await import("data:text/javascript;base64,"+Buffer.from(code).toString("base64"));
const config=[2,8,false,15,false];
const batch={training:true,completed:false,config,mode:"intlstud",pending:null,gk_left:2,outfield_left:8,train_remaining:10,trained:5,review_token:"opaque-account-batch-token"};
const read=(summary,start_token="start-account-token")=>({review:{summary,start_token}});
test("no startup while record is unreadable, pending, invalid, busy, or has mismatched mode/config",()=>{
  assert.ok(studGuardBlockReason(null,batch.mode,config,false));
  assert.ok(studGuardBlockReason({error:"当前账号无法核实"},batch.mode,config,false));
  assert.ok(studGuardBlockReason(read(batch),"intlstudtrain",config,false));
  assert.ok(studGuardBlockReason(read(batch),batch.mode,[2,9,false,15,false],false));
  assert.ok(studGuardBlockReason(read(batch),batch.mode,config,true));
  assert.ok(studGuardBlockReason(read({...batch,pending:"train"}),batch.mode,config,false));
  assert.ok(studGuardBlockReason(read({...batch,pending:"unknown"}),batch.mode,config,false));
  assert.ok(studGuardBlockReason(read({...batch,gk_left:-1}),batch.mode,config,false));
  assert.ok(studGuardBlockReason(read({...batch,review_token:""}),batch.mode,config,false));
  assert.equal(studGuardBlockReason(read(batch),batch.mode,config,false),null);
  assert.equal(studGuardBlockReason(read(null),batch.mode,config,false),null);
  assert.ok(studGuardBlockReason(read(null,""),batch.mode,config,false));
});
test("no-ledger account review must still match exact opaque token; completed manual must discard, queue skips",()=>{
  assert.equal(validStudGuardReview({summary:null,start_token:""}),false);
  assert.equal(sameStudGuardReview({summary:null,start_token:"a"},{summary:null,start_token:"b"}),false);
  assert.ok(sameStudGuardReview({summary:null,start_token:"a"},{summary:null,start_token:"a"}));
  assert.ok(studGuardBlockReason(read({...batch,completed:true}),batch.mode,config,false));
  assert.equal(studGuardBlockReason(read({...batch,completed:true}),batch.mode,config,false,true),null);
  assert.ok(studGuardChoiceAllowed({...batch,completed:true},"discard"));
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
  for (const patch of [{review_token:"different-account"},{pending:"train"},{trained:6},{mode:"intlstudbuy"},{gk_left:1},{train_remaining:9},{outfield_left:7},{completed:true},{training:false},{config:[2,9,false,15,false]}]) {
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


test("ledger panel is hidden on normal reads and only shows actionable blockers",()=>{
  const action=(record,mode=batch.mode,cfg=config,queued=false) =>
    studGuardPanelAction(record,studGuardBlockReason(record,mode,cfg,false,queued));
  assert.equal(action(null),"hidden");
  assert.equal(action(read(null)),"hidden");
  assert.equal(action(read(batch)),"hidden");
  assert.equal(action(read({...batch,completed:true}),batch.mode,config,true),"hidden");
  assert.equal(action({error:"账本不可读"}),"retry");
  assert.equal(action(read(batch,"")),"retry");
  assert.equal(action(read({...batch,pending:"train"})),"reconcile");
  assert.equal(action(read({...batch,pending:"buy_gk"}), "intlstudtrain"),"reconcile");
  assert.equal(action(read(batch),"intlstudtrain"),"discard");
  assert.equal(action(read(batch),batch.mode,[2,9,false,15,false]),"discard");
  assert.equal(action(read({...batch,completed:true})),"discard");
});

test("turning off resumeOldBatch unblocks reconciled old batches without bypassing pending or invalid reads",()=>{
  const action=(record,mode=batch.mode,cfg=config,queued=false,resumeOldBatch=false)=>
    studGuardPanelAction(record,studGuardBlockReason(record,mode,cfg,false,queued,resumeOldBatch));
  // Reconciled old batch with mismatched mode, mismatched config, or completed is unblocked.
  assert.equal(studGuardBlockReason(read(batch),"intlstudtrain",config,false,false,false),null);
  assert.equal(studGuardBlockReason(read(batch),batch.mode,[2,9,false,15,false],false,false,false),null);
  assert.equal(studGuardBlockReason(read({...batch,completed:true}),batch.mode,config,false,false,false),null);
  assert.equal(action(read(batch),"intlstudtrain"),"hidden");
  assert.equal(action(read(batch),batch.mode,[2,9,false,15,false]),"hidden");
  assert.equal(action(read({...batch,completed:true})),"hidden");
  // Pending debit, unreadable, invalid, or busy must still block even when resumeOldBatch is false.
  assert.ok(studGuardBlockReason(read({...batch,pending:"train"}),batch.mode,config,false,false,false));
  assert.equal(action(read({...batch,pending:"train"})),"reconcile");
  assert.ok(studGuardBlockReason(null,batch.mode,config,false,false,false));
  assert.ok(studGuardBlockReason({error:"当前账号无法核实"},batch.mode,config,false,false,false));
  assert.ok(studGuardBlockReason(read(batch,""),batch.mode,config,false,false,false));
  assert.ok(studGuardBlockReason(read(batch),batch.mode,config,true,false,false));
  // When resumeOldBatch is true, mismatch message points out the toggle option.
  assert.match(studGuardBlockReason(read(batch),"intlstudtrain",config,false,false,true),/继续旧批次/);
});
