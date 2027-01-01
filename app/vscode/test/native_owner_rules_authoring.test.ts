import test from 'node:test';
import assert from 'node:assert/strict';
import {mkdtemp,mkdir,cp,rm,stat} from 'node:fs/promises';
import os from 'node:os';
import path from 'node:path';
import {NativeGlobalRulesAuthoringClient,canonicalGlobalRulesLaunch,type GlobalRulesReview} from '../src/native_owner_rules_authoring';
import {FrameDecoder,encode} from '../src/rpc';

test('ordinary TS frame decoder rejects the new owner authority before its caller sees it',()=>{
 let calls=0;
 const d=new FrameDecoder(()=>calls++);
 const frame=encode({direction:{case:'applicationResponse',value:{requestId:1n,result:{case:'capabilities',value:{
  protocolVersion:1,nativeOwnerRulesWrite:true,nativeReviewCancellation:true}}}}});
 assert.throws(()=>d.feed(frame),/Unexpected native Rules authoring capability/);
 assert.equal(calls,0);
});

// Use only an explicitly supplied disposable synthetic library + actual
// newly built daemon. No workspace, credentials, real provider or network.
const actual=!!process.env.LITSHOP_TEST_OWNER_RULES_DAEMON&&!!process.env.LITSHOP_TEST_OWNER_RULES_LIBRARY;
const exists=async(file:string)=>{try{await stat(file);return true}catch(e){if((e as NodeJS.ErrnoException).code==='ENOENT')return false;throw e}};
function deferred<T>(){
 let resolve!:(v:T)=>void;const promise=new Promise<T>(r=>{resolve=r});return {promise,resolve};
}
test('actual Rust private Rules stdio + TS trusted host: denial, exact cancellation, immutable review, CAS, clear, reopen', {skip:!actual,timeout:30000},async()=>{
 const base=await mkdtemp(path.join(os.tmpdir(),'litshop-rules-native-ts-'));
 const library=path.join(base,'library'),config=path.join(base,'config','litshop'),db=path.join(config,'study-owner-rules.sqlite3');
 const exe=process.env.LITSHOP_TEST_OWNER_RULES_DAEMON!;
 let c:NativeGlobalRulesAuthoringClient|undefined,other:NativeGlobalRulesAuthoringClient|undefined;
 try{
  await cp(process.env.LITSHOP_TEST_OWNER_RULES_LIBRARY!,library,{recursive:true});
  await mkdir(config,{recursive:true});
  const launch=await canonicalGlobalRulesLaunch({executable:exe,library},config);
  const shown:GlobalRulesReview[]=[];
  let decision:()=>Promise<boolean>=async()=>false;
  let currentSignal:AbortSignal|undefined;
  const host={confirmRules:async(review:GlobalRulesReview,signal:AbortSignal)=>{
   shown.push(review);currentSignal=signal;
   return decision();
  }};
  c=await NativeGlobalRulesAuthoringClient.connect(launch,host,undefined,10000);
  const empty=await c.read();assert.deepEqual(empty,{level:'global',savedRevision:'0',rules:[]});
  assert(!await exists(db));
  assert.equal((await c.edit(empty,['Synthetic owner rule, declined'])).status,'before_commit');
  assert(!await exists(db));
  assert.equal(shown.length,1);assert.deepEqual(shown[0],{level:'global',savedRevision:'0',previous:[],next:['Synthetic owner rule, declined'],clearsLayer:false,futureLaunchOnly:true});
  assert(Object.isFrozen(shown[0])&&Object.isFrozen(shown[0].previous)&&Object.isFrozen(shown[0].next));
  await assert.rejects(c.edit(empty,['Replay rejected']));
  assert.equal(shown.length,1);
  // Real reverse challenge observed before abort. The positive callback
  // deliberately resolves late; the TS host must never transmit it.
  const entered=deferred<void>(),late=deferred<boolean>();
  decision=()=>{entered.resolve();return late.promise};
  const signal=new AbortController();
  const cancelled=c.edit(await c.read(),['Synthetic aborted rule'],signal.signal);
  await entered.promise;signal.abort();
  const stopped=await cancelled;
  assert.deepEqual(stopped,{status:'before_commit',cancelled:true,catalogInitializationAttempted:false,cancel:'accepted_before_commit'});
  assert(currentSignal?.aborted);late.resolve(true);await Promise.resolve();
  assert(!await exists(db));assert.equal((await c.read()).savedRevision,'0');
  // Explicit approval and an exact new saved row. No config profile, Agent
  // execution or unrelated scope is part of the reviewed host operation.
  decision=async()=>true;
  assert.deepEqual(await c.edit(await c.read(),['Review original evidence','Use relative paths.']),{status:'committed',revision:'1',cancel:'not_requested'});
  assert(await exists(db));
  const old=await c.read();assert.deepEqual(old.rules,['Review original evidence','Use relative paths.']);
  // A distinct explicitly selected native settings owner may change the
  // same row; the first held view must be denied before asking again.
  other=await NativeGlobalRulesAuthoringClient.connect(launch,{confirmRules:async()=>true},undefined,10000);
  assert.deepEqual(await other.edit(await other.read(),['New exact rule']),{status:'committed',revision:'2',cancel:'not_requested'});
  await other.dispose();other=undefined;
  const prior=shown.length;assert.deepEqual(await c.edit(old,['Stale must not overwrite']),{status:'not_attempted'});assert.equal(shown.length,prior);
  const updated=await c.read();assert.deepEqual(updated,{level:'global',savedRevision:'2',rules:['New exact rule']});
  assert.deepEqual(await c.edit(updated,[]),{status:'committed',revision:'3',cancel:'not_requested'});
  assert.equal(shown.at(-1)?.clearsLayer,true);
  assert.deepEqual(await c.edit(await c.read(),[]),{status:'unchanged',revision:'3',cancel:'not_requested'});
  await c.dispose();c=undefined;
  // Real database reopen, not a receipt projected from the previous draft.
  const reopened=await NativeGlobalRulesAuthoringClient.connect(launch,{confirmRules:async()=>{throw Error('Unexpected review')}},undefined,10000);
  c=reopened;assert.deepEqual(await reopened.read(),{level:'global',savedRevision:'3',rules:[]});
 }finally{await other?.dispose();await c?.dispose();await rm(base,{recursive:true,force:true})}
});

test('actual Rust private Rules stdio: panel disposal during native modal retires owner, no late approval', {skip:!actual,timeout:20000},async()=>{
 const base=await mkdtemp(path.join(os.tmpdir(),'litshop-rules-native-dispose-'));
 const library=path.join(base,'library'),config=path.join(base,'config','litshop'),db=path.join(config,'study-owner-rules.sqlite3');
 let c:NativeGlobalRulesAuthoringClient|undefined;
 try{
  await cp(process.env.LITSHOP_TEST_OWNER_RULES_LIBRARY!,library,{recursive:true});await mkdir(config,{recursive:true});
  const launch=await canonicalGlobalRulesLaunch({executable:process.env.LITSHOP_TEST_OWNER_RULES_DAEMON!,library},config);
  const entered=deferred<AbortSignal>(),late=deferred<boolean>();
  c=await NativeGlobalRulesAuthoringClient.connect(launch,{confirmRules:async(_,signal)=>{entered.resolve(signal);return late.promise}},undefined,10000);
  const editing=c.edit(await c.read(),['Do not save closed panel']);
  const modal=await entered.promise;
  const closed=c.dispose();assert(modal.aborted);
  late.resolve(true);
  const result=await editing;await closed;
  // EOF might deliver the authentic precommit result before daemon exit,
  // or transport may end without it. Either way never report success.
  assert(['before_commit','commit_unconfirmed'].includes(result.status));
  assert(!await exists(db));c=undefined;
  c=await NativeGlobalRulesAuthoringClient.connect(launch,{confirmRules:async()=>false},undefined,10000);
  assert.deepEqual(await c.read(),{level:'global',savedRevision:'0',rules:[]});
 }finally{await c?.dispose();await rm(base,{recursive:true,force:true})}
});
