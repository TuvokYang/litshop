import { test } from 'node:test';
import assert from 'node:assert/strict';
import { createHash, randomUUID } from 'node:crypto';
import { create } from '@bufbuild/protobuf';
import { ItemDetailSchema, MutationReceiptSchema, MutationDisposition } from '../../../crates/litshop-rpc/proto/generated/ts/litshop/application/v1/application_pb';
import { createOperation, editOperation, type Scope } from '../src/rpc';
import { RecoveryLedger, MAX_LEDGER, scopeFingerprint, proposalFingerprint, unresolved, type LedgerStorage, type LedgerEntry } from '../src/recovery_ledger';
const sha=(s:string)=>createHash('sha256').update(s).digest('hex');
const scope:Scope={executable:'/owner-private/program/litshopd',library:'/owner-private/literature',researchBase:'/owner-private/study',metadataWrites:true};
const fingerprint=scopeFingerprint(scope);
function store(initial?:unknown){
  let saved=initial;let writes=0;let fail=false;
  const storage:LedgerStorage={read:()=>saved,write:async value=>{if(fail)throw Error('Disk full');saved=JSON.parse(JSON.stringify(value));writes++;}};
  return {storage,get value(){return saved;},get writes(){return writes;},fail(){fail=true;}};
}
function binding(operation=createOperation({title:'Private synthetic title'}),fp=fingerprint){
  return {operationId:operation.operationId,scopeFingerprint:fp,requestSha256:proposalFingerprint(operation),reviewSha256:sha(operation.operationId)};
}
function receipt(entry:LedgerEntry,disposition:MutationDisposition){
  return create(MutationReceiptSchema,{operationId:entry.operationId,reviewSha256:entry.reviewSha256,disposition,item:{id:randomUUID(),title:'Private synthetic receipt title',revision:2n}});
}
test('recovery ledger persists only whitelisted minimal identity and hashes; no path or proposal',async()=>{
  const s=store(),ledger=new RecoveryLedger(s.storage);
  const op=createOperation({title:'Sensitive synthetic title',creators:['Synthetic person'],abstractText:{value:'Synthetic secret abstract'}});
  const entry=await ledger.dispatch(binding(op),42);
  assert(unresolved(entry));
  const raw=JSON.stringify(s.value);
  assert(!raw.includes('owner-private'));assert(!raw.includes('Sensitive synthetic'));assert(!raw.includes('Synthetic person'));assert(!raw.includes('Synthetic secret'));assert(!raw.includes('ownerSession'));
  const disk=JSON.parse(raw);
  assert.deepEqual(Object.keys(disk).sort(),['entries','version']);
  assert.deepEqual(Object.keys(disk.entries[0]).sort(),['createdAtMs','disposition','operationId','requestSha256','reviewSha256','scopeFingerprint','updatedAtMs']);
  assert(ledger.matchesProposal(entry,scope,op));
  assert(!ledger.matchesProposal(entry,{...scope,library:'/changed'},op));
  assert(!ledger.matchesProposal(entry,scope,{...op,after:{...op.after,title:'Changed'}}));
  const restored=new RecoveryLedger(s.storage);assert(restored.valid);assert.deepEqual(restored.forScope(fingerprint),[entry]);
  // Opening/reloading status never replays transport or rewrites storage.
  assert.equal(s.writes,1);
  assert.throws(()=>restored.find(op.operationId,scopeFingerprint({...scope,library:'/elsewhere'})),/another reviewed scope/);
  assert.deepEqual(restored.forScope(scopeFingerprint({...scope,library:'/elsewhere'})),[]);
});
test('proposal fingerprint binds ordered fields, optional presence, and exact edit revision/manifest',()=>{
  const a=createOperation({title:'A',creators:['X','Y'],doi:{value:''}});
  assert.notEqual(proposalFingerprint(a),proposalFingerprint({...a,after:{...a.after,doi:undefined}}));
  assert.notEqual(proposalFingerprint(a),proposalFingerprint({...a,after:{...a.after,creators:['Y','X']}}));
  const d=create(ItemDetailSchema,{summary:{id:randomUUID(),title:'A',revision:1n},editable:{title:'A'},manifestSha256:sha('manifest')});
  const op=editOperation(d,{title:'B'});
  const b={...op,detail:{...d,summary:{...d.summary!,revision:2n}}};
  const c={...op,detail:{...d,manifestSha256:sha('other')}};
  assert.notEqual(proposalFingerprint(op),proposalFingerprint(b as typeof op));
  assert.notEqual(proposalFingerprint(op),proposalFingerprint(c as typeof op));
});
test('receipt transition matches original digest, ignores item data, and prevents terminal recommit',async()=>{
  const s=store(),ledger=new RecoveryLedger(s.storage),b=binding();
  const entry=await ledger.dispatch(b,1);
  await assert.rejects(ledger.dispatch({...b,requestSha256:sha('changed')},2),/binding changed/);
  await assert.rejects(ledger.observe(fingerprint,{...receipt(entry,MutationDisposition.COMMITTED),reviewSha256:sha('wrong')},2),/binding differs/);
  const inDoubt=await ledger.observe(fingerprint,receipt(entry,MutationDisposition.IN_DOUBT),2);
  assert.equal(inDoubt?.disposition,'in-doubt');
  const retry=await ledger.dispatch(b,3);assert.equal(retry.createdAtMs,1);assert.equal(retry.updatedAtMs,3);
  const committed=await ledger.observe(fingerprint,receipt(entry,MutationDisposition.COMMITTED),4);
  assert.equal(committed?.disposition,'committed');
  assert(!JSON.stringify(s.value).includes('Private synthetic receipt title'));
  await assert.rejects(ledger.dispatch(b,5),/already terminal/);
  const late=await ledger.observe(fingerprint,receipt(entry,MutationDisposition.IN_DOUBT),5);
  assert.equal(late?.disposition,'committed');
  assert.equal((await ledger.observe(fingerprint,receipt({...entry,operationId:randomUUID()},MutationDisposition.COMMITTED))),undefined);
});
test('durable write fails closed before dispatch; restart malformed ledger never overwrites evidence',async()=>{
  const s=store(),ledger=new RecoveryLedger(s.storage);
  s.fail();
  await assert.rejects(ledger.dispatch(binding()),/Disk full/);assert.deepEqual(ledger.all(),[]);assert.equal(s.writes,0);
  const corrupt=store({version:1,entries:[{operationId:randomUUID(),rawProposal:'Do not discard'}]});
  const blocked=new RecoveryLedger(corrupt.storage);
  assert(!blocked.valid);assert.throws(()=>blocked.all(),/index invalid/);
  await assert.rejects(blocked.dispatch(binding()),/index invalid/);assert.equal(corrupt.writes,0);assert(JSON.stringify(corrupt.value).includes('Do not discard'));
});
test('bounded ledger preserves every unresolved operation and prunes only terminal records',async()=>{
  const s=store(),ledger=new RecoveryLedger(s.storage);
  const first=await ledger.dispatch(binding(),1);const second=await ledger.dispatch(binding(),2);
  await ledger.observe(fingerprint,receipt(second,MutationDisposition.COMMITTED),3);
  await Promise.all(Array.from({length:MAX_LEDGER-2},(_,index)=>ledger.dispatch(binding(),index+5)));
  assert.equal(ledger.all().length,MAX_LEDGER);
  await ledger.dispatch(binding(),MAX_LEDGER+5);
  assert.equal(ledger.all().length,MAX_LEDGER);
  assert(ledger.find(first.operationId,fingerprint));assert.equal(ledger.find(second.operationId,fingerprint),undefined);
  await assert.rejects(ledger.dispatch(binding(),MAX_LEDGER+6),/full of unresolved/);
  assert.equal(ledger.all().length,MAX_LEDGER);
});

test('separate recovery state is durable without replacing original hash; NoJournal acknowledgement is not a commit',async()=>{
  const s=store(),ledger=new RecoveryLedger(s.storage);
  const record=await ledger.dispatch(binding(),1);
  const state=await ledger.recoveryDispatch(record,sha('native current state'),2);
  assert.equal(state.reviewSha256,record.reviewSha256);
  assert.equal(state.requestSha256,record.requestSha256);
  assert.equal(state.recoveryStateSha256,sha('native current state'));
  assert(unresolved(state));
  const restarted=new RecoveryLedger(s.storage);
  assert.equal(restarted.find(record.operationId,record.scopeFingerprint)?.recoveryStateSha256,state.recoveryStateSha256);
  await assert.rejects(restarted.recoveryDispatch({...record,requestSha256:sha('wrong')},sha('anything'),3),/binding changed/);
  const acknowledged=await restarted.acknowledgeNoJournal(state,sha('no native journal state'),3);
  assert.equal(acknowledged.disposition,'no-journal-inspected');
  assert(!unresolved(acknowledged));
  await assert.rejects(restarted.dispatch(binding({kind:'create',operationId:record.operationId,after:createOperation({title:'Private synthetic title'}).after})),/binding changed|already terminal/);
  assert.equal(restarted.find(record.operationId,record.scopeFingerprint)?.reviewSha256,record.reviewSha256);
});

test('committed authority receipt with a native action is NOT a terminal recovery record',async()=>{
  const s=store(),ledger=new RecoveryLedger(s.storage);
  const entry=await ledger.dispatch(binding(),1);
  const terminal=await ledger.observe(fingerprint,receipt(entry,MutationDisposition.COMMITTED),2);
  assert(terminal&&!unresolved(terminal));
  const waiting=await ledger.noteActionable(terminal,sha('native finalize receipt state'),3);
  assert(unresolved(waiting));assert.equal(waiting.disposition,'committed');
  // Even a committed event cannot clear the still-required native action.
  const event=await ledger.observe(fingerprint,receipt(entry,MutationDisposition.COMMITTED),4);
  assert(event&&unresolved(event));
  const recovery=await ledger.recoveryDispatch(waiting,sha('native finalize review'),5);
  assert(unresolved(recovery));
  const done=await ledger.observe(fingerprint,receipt(entry,MutationDisposition.ALREADY_COMMITTED),6,true);
  assert(done&&!unresolved(done));assert.equal(done.disposition,'committed');
});
