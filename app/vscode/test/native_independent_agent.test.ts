import {test} from 'node:test';
import assert from 'node:assert/strict';
import {mkdtemp,mkdir,writeFile,readFile,rm,realpath,readdir,cp,statfs} from 'node:fs/promises';
import os from 'node:os';
import path from 'node:path';
import {randomUUID} from 'node:crypto';
import {canonicalNativeIndependentLaunch,NativeIndependentAgentClient} from '../src/native_independent_agent';
import {NativeIndependentBridge} from '../src/native_independent_bridge';
import {ApplicationClient,canonicalScope,PreviewAvailability} from '../src/rpc';
import {create} from '@bufbuild/protobuf';
import {NativeIndependentControlResultSchema} from '../../../crates/litshop-rpc/proto/generated/ts/litshop/application/v1/application_pb';
import type {NativeIndependentState,NativeIndependentView} from '../../../ui/webview/src/native-independent-contract';
async function setup(mode='normal'){
 const dir=await mkdtemp(path.join(os.tmpdir(),'litshop-native-chat-test-')),library=path.join(dir,'library'),configRoot=path.join(dir,'litshop'),executable=path.join(dir,'litshopd');
 await mkdir(library);await mkdir(configRoot);await writeFile(path.join(configRoot,'fixture-mode'),mode);
 await writeFile(executable,'#!'+process.execPath+'\nrequire('+JSON.stringify(path.join(__dirname,'native_independent_peer.js'))+')\n',{mode:0o700});
 const launch=await canonicalNativeIndependentLaunch({executable,library},configRoot);
 return {dir,library,configRoot,executable,launch};
}
const delay=(ms:number)=>new Promise(r=>setTimeout(r,ms));
async function until(fn:()=>boolean){for(let i=0;i<100;i++){if(fn())return;await delay(30)}throw Error('fixture deadline')}
test('native ordinary chat exact reverse launch/auth and admitted send/stop/close without browser approvals',{skip:process.platform==='win32'},async()=>{
 const f=await setup();let client:NativeIndependentAgentClient|undefined,bridge:NativeIndependentBridge|undefined;
 try{
  let launchReviews=0,authReviews=0,nativeAllowed=false;
  client=await NativeIndependentAgentClient.connect(f.launch,{confirmLaunch:async v=>{
   launchReviews++;assert.equal(v.profileName,'Reviewed profile');assert.equal(v.executableSha256,'a'.repeat(64));assert.deepEqual(v.argv,['acp']);assert.deepEqual(v.environmentRefs,['SERVICE_KEY']);assert.equal(v.osContained,false);return nativeAllowed;
  },selectAuth:async list=>{authReviews++;assert.equal(list[0].name,'Local auth method');return list[0].selectionId}});
  const page=await client.chats();await assert.rejects(client.selectChat({...page.chats[0]}));await client.selectChat(page.chats[0]);
  const snapshots:NativeIndependentView[]=[],warnings:string[]=[];
  bridge=new NativeIndependentBridge(client,'zh-CN',async p=>p[0],s=>snapshots.push(s),w=>warnings.push(w));
  const latest=()=>snapshots.at(-1)!;
  const click=(operation:string,text?:string,revision=latest().revision)=>bridge!.receive({version:1,type:'nativeChat.intent',operation,revision,...(text!==undefined?{text}:{})});
  await bridge.receive({version:1,type:'nativeChat.ready'});assert.equal(latest().state.canStart,true);
  await bridge.receive({version:1,type:'nativeChat.intent',operation:'start',revision:latest().revision,approved:true});
  assert.equal(launchReviews,0);
  const old=latest().revision;await click('start');assert.equal(launchReviews,1);assert.equal(latest().state.canStart,true);
  await click('start',undefined,old);assert.equal(launchReviews,1);nativeAllowed=true;await click('start');
  await until(()=>latest().state.canSend);assert.equal(launchReviews,2);assert.equal(authReviews,1);
  const before=latest().revision;await click('send','actual native click');assert.equal(latest().state.canStop,true);
  assert.equal(latest().history[0].chunks[0].text,'actual native click');assert.equal(latest().clearDraft,'actual native click');
  await click('send','replay',before);await click('stop');assert.equal(latest().state.canSend,true);
  await click('close');assert.equal(latest().state.phase,'closed');assert.equal(launchReviews,2);
  assert.deepEqual(warnings,['stale','stale']);assert.equal(await readFile(path.join(f.configRoot,'native-receipts'),'utf8'),'1:false\n1:true\n2:true\n3:true\n4:true\n');
  const wire=JSON.stringify(snapshots);assert(!wire.includes('SERVICE_KEY')&&!wire.includes('Reviewed profile')&&!wire.includes(f.configRoot)&&!wire.includes('ownerSession')&&!wire.includes('selectionId')&&!wire.includes('reviewSha256')&&!wire.includes('sessionEpoch'));
 }finally{bridge?.dispose();await client?.dispose();await rm(f.dir,{recursive:true,force:true})}
});
test('forged reverse action never prompts or receives approval; ordinary connection refuses owner capability',{skip:process.platform==='win32'},async()=>{
 const f=await setup('forged-action');let client:NativeIndependentAgentClient|undefined;
 try{
  await assert.rejects(ApplicationClient.connect(await canonicalScope(f),{preview:()=>PreviewAvailability.UNSUPPORTED}));
  let prompted=0;
  client=await NativeIndependentAgentClient.connect(f.launch,{confirmLaunch:async()=>{prompted++;return true},selectAuth:async()=>undefined});
  const page=await client.chats();await client.selectChat(page.chats[0]);const profiles=await client.profiles();await client.status();
  await assert.rejects(client.control('start',undefined,profiles[0]));assert.equal(prompted,0);assert.equal(client.isClosed,true);
 }finally{await client?.dispose();await rm(f.dir,{recursive:true,force:true})}
});
test('forged auth epoch denied without a native auth picker',{skip:process.platform==='win32'},async()=>{
 const f=await setup('forged-auth');let client:NativeIndependentAgentClient|undefined;
 try{
  let auth=0;
  client=await NativeIndependentAgentClient.connect(f.launch,{confirmLaunch:async()=>true,selectAuth:async()=>{auth++;return undefined}});
  const page=await client.chats();await client.selectChat(page.chats[0]);const profiles=await client.profiles();await client.status();await client.control('start',undefined,profiles[0]);
  await assert.rejects(client.status());assert.equal(auth,0);assert.equal(client.isClosed,true);
 }finally{await client?.dispose();await rm(f.dir,{recursive:true,force:true})}
});
test('closing transport while native modal pending never releases late approval',{skip:process.platform==='win32'},async()=>{
 const f=await setup();let client:NativeIndependentAgentClient|undefined;
 try{
  let entered!:()=>void,resolve!:()=>void;const started=new Promise<void>(r=>entered=r),decision=new Promise<boolean>(r=>resolve=()=>r(true));
  client=await NativeIndependentAgentClient.connect(f.launch,{confirmLaunch:async()=>{entered();return decision},selectAuth:async()=>undefined});
  const p=await client.chats();await client.selectChat(p.chats[0]);const choices=await client.profiles();await client.status();
  const rejected=assert.rejects(client.control('start',undefined,choices[0]));await started;await client.dispose();resolve();await rejected;
  await assert.rejects(readFile(path.join(f.configRoot,'native-receipts')));
 }finally{await client?.dispose();await rm(f.dir,{recursive:true,force:true})}
});

test('archive failure after admission never replays the prompt',{skip:process.platform==='win32'},async()=>{
 const f=await setup('archive-failed');let client:NativeIndependentAgentClient|undefined,bridge:NativeIndependentBridge|undefined;
 try{
  client=await NativeIndependentAgentClient.connect(f.launch,{confirmLaunch:async()=>true,selectAuth:async c=>c[0].selectionId});
  const page=await client.chats();await client.selectChat(page.chats[0]);
  const snapshots:NativeIndependentView[]=[],warnings:string[]=[];
  bridge=new NativeIndependentBridge(client,'zh-CN',async p=>p[0],s=>snapshots.push(s),w=>warnings.push(w));
  await bridge.receive({version:1,type:'nativeChat.ready'});
  await bridge.receive({version:1,type:'nativeChat.intent',revision:snapshots.at(-1)!.revision,operation:'start'});
  await until(()=>snapshots.at(-1)!.state.canSend);
  const send={version:1,type:'nativeChat.intent',revision:snapshots.at(-1)!.revision,operation:'send',text:'single admission'};
  await bridge.receive(send);assert.deepEqual(warnings,['archive-failed']);
  assert.equal(snapshots.at(-1)!.state.canSend,false);await bridge.receive(send);
  assert.equal(await readFile(path.join(f.configRoot,'native-receipts'),'utf8'),'1:true\n2:true\n');
 }finally{bridge?.dispose();await client?.dispose();await rm(f.dir,{recursive:true,force:true})}
});
test('explicit reviewed distinct workspace base permits new independent chat; read-only scope does not',{skip:process.platform==='win32'},async()=>{
 const f=await setup();let c:NativeIndependentAgentClient|undefined;
 try{
  c=await NativeIndependentAgentClient.connect(f.launch,{confirmLaunch:async()=>false,selectAuth:async()=>undefined});
  assert.equal(c.canCreate,false);await assert.rejects(c.createChat());await c.dispose();
  const base=path.join(f.dir,'standalone-workspaces');await mkdir(base);
  await assert.rejects(canonicalNativeIndependentLaunch(f,f.configRoot,f.library));
  const launch=await canonicalNativeIndependentLaunch(f,f.configRoot,base);
  c=await NativeIndependentAgentClient.connect(launch,{confirmLaunch:async()=>false,selectAuth:async()=>undefined});
  assert.equal(c.canCreate,true);await c.createChat();const status=await c.status();assert.equal(status.state.canStart,true);assert.equal(status.history[0].summary.messageCount,0);
 }finally{await c?.dispose();await rm(f.dir,{recursive:true,force:true})}
});

// Actual cross-language acceptance: the same owner client and NativeBridge
// used by the VS Code command drive the real Rust daemon, real ACP peer and
// persistent independent SQLite catalog. Only an explicitly supplied local
// test binary with compiled synthetic ACP peer support; no commercial model,
// actual account, ambient credentials or fixture browser routes.
test('actual native TS HostBridge drives Rust ACP owner and reopens SQLite history',{skip:!process.env.LITSHOP_TEST_NATIVE_INDEPENDENT_DAEMON||!process.env.LITSHOP_TEST_NATIVE_INDEPENDENT_LIBRARY||process.platform!=='linux',timeout:120000},async()=>{
 const executable=await realpath(process.env.LITSHOP_TEST_NATIVE_INDEPENDENT_DAEMON!);
 assert.equal(path.basename(executable),'litshopd');
 // The production Linux workspace review intentionally rejects tmpfs,
 // NFS, and unverified mounts. Supply a supported local fixture TMPDIR.
 assert.ok([0xef53,0x58465342,0x9123683e].includes((await statfs(os.tmpdir())).type>>>0),'native ACP test TMPDIR must be verified ext/XFS/Btrfs');
 const dir=await mkdtemp(path.join(os.tmpdir(),'litshop-native-wire-test-')),library=path.join(dir,'library'),configRoot=path.join(dir,'config','litshop'),workspaceBase=path.join(dir,'chats');
 const emptyLibrary=await realpath(process.env.LITSHOP_TEST_NATIVE_INDEPENDENT_LIBRARY!);
 // Copy only an explicitly supplied EMPTY, Core-initialized test library.
 assert.deepEqual(await readdir(path.join(emptyLibrary,'units')),[]);
 assert.deepEqual(await readdir(path.join(emptyLibrary,'staging')),[]);
 assert.ok((await readdir(emptyLibrary)).every(f=>['units','staging','.writer.lock','index-projection.json','library.sqlite'].includes(f)),'only a fresh empty Core test library may be copied');
 await cp(emptyLibrary,library,{recursive:true});await mkdir(configRoot,{recursive:true});await mkdir(workspaceBase);
 const savedProfileIds:string[]=[randomUUID(),randomUUID()];
 await writeFile(path.join(configRoot,'agent-profiles.json'),JSON.stringify({format_version:4,profiles:['--synthetic-acp-peer-v1','--synthetic-acp-auth-peer-v1'].map((arg,i)=>({
  id:savedProfileIds[i],revision:1,name:i?'Selected auth ACP':'Selected plain ACP',program:executable,args:[arg],cwd:null,environment_refs:[],timeout_seconds:10,context_budget:128000,enabled:true,research_access:'off',allow_library_scope:false,research_tools:[]
 })),default_id:null}),{mode:0o600});
 // AgentRegistry::save maintains this publication lock. Match the real
 // saved-profile fixture without bypassing registry lease checks.
 await writeFile(path.join(configRoot,'agent-profiles.json.lock'),'',{mode:0o600});
 let client:NativeIndependentAgentClient|undefined,bridge:NativeIndependentBridge|undefined,reopened:NativeIndependentAgentClient|undefined;
 try{
  const approved=await canonicalNativeIndependentLaunch({executable,library},configRoot,workspaceBase);
  let launches=0,authReviews=0,allowStart=false,allowAuth=false,selectedName='Selected plain ACP';
  const launchDetails:string[]=[];
  client=await NativeIndependentAgentClient.connect(approved,{confirmLaunch:async review=>{
   launches++;assert.equal(review.program,executable);assert.match(review.executableSha256,/^[a-f0-9]{64}$/);assert.ok(review.workspace.startsWith(workspaceBase+path.sep)&&review.workspace.endsWith(path.sep+'workspace'));
   assert.equal(review.workingDirectory,undefined);assert.equal(review.osContained,false);assert.deepEqual(review.environmentRefs,[]);assert.equal(review.argv.length,1);assert.ok(review.argv[0].startsWith('--synthetic-acp-'));assert.ok(review.networkSummary);
   launchDetails.push(review.profileName);return allowStart;
  },selectAuth:async choices=>{authReviews++;assert.equal(choices.length,1);assert.equal(choices[0].name,'Synthetic owner authentication');assert.notEqual(choices[0].selectionId,'fixture-native-auth-method');return allowAuth?choices[0].selectionId:undefined}});
  await client.createChat();
  const snapshots:NativeIndependentView[]=[],warnings:string[]=[];
  bridge=new NativeIndependentBridge(client,'zh-CN',async choices=>{
   assert.equal(choices.length,2,'actual registry available');
   assert.ok(choices.every(c=>!savedProfileIds.includes(c.selectionId)));
   return choices.find(c=>c.name===selectedName);
  },s=>snapshots.push(s),w=>warnings.push(w));
  const latest=()=>snapshots.at(-1)!;
  const click=(operation:string,text?:string)=>bridge!.receive({version:1,type:'nativeChat.intent',revision:latest().revision,operation,...(text!==undefined?{text}:{})});
  // Polling/refresh is deliberately bounded and no control click gets
  // rebound or replayed. Wait for the current actual visible snapshot.
  const waitFor=async(fn:()=>boolean)=>{for(let i=0;i<1200;i++){if(fn())return;assert.equal(warnings.length,0,JSON.stringify({warnings,state:latest().state,count:latest().history[0].summary.messageCount}));await delay(25)}throw Error('actual native ACP lifecycle deadline: '+JSON.stringify({phase:latest().state.phase,outcome:latest().state.outcome,workerReaped:latest().state.workerReaped,canStart:latest().state.canStart,canSend:latest().state.canSend,canClose:latest().state.canClose,canStop:latest().state.canStop,busy:latest().busy,warnings}))};
  await bridge.receive({version:1,type:'nativeChat.ready'});const chatId=latest().history[0].summary.id;
  assert.equal(latest().state.canStart,true);assert.equal(latest().history[0].summary.messageCount,0);
  await click('start');assert.equal(launches,1,'first real launch review: '+JSON.stringify({warnings,phase:latest().state.phase,closed:client.isClosed}));assert.equal(latest().state.canStart,true);assert.equal(latest().history[0].summary.messageCount,0);
  allowStart=true;await click('start');await waitFor(()=>latest().state.canSend);
  const secret='sk-proj-SyntheticCode0123456789Example',prompt='native TS owner '+secret;
  await click('send',prompt);await waitFor(()=>latest().state.canSend&&latest().state.outcome==='completed'&&latest().history[0].summary.messageCount===2);
  assert.ok(latest().history[0].chunks.some(c=>c.human&&c.text.includes('******')));assert.ok(latest().history[0].chunks.some(c=>!c.human));
  assert.ok(latest().history[0].chunks.every(c=>!c.text.includes(secret)));
  // Require observed provider output before testing in-flight cancellation;
  // cancelling a queued turn before dispatch is a separate valid outcome.
  await click('send','cancel real TS wire turn');await waitFor(()=>latest().state.canStop&&!!latest().state.activeText&&!latest().busy);
  await click('stop');await waitFor(()=>latest().state.canSend&&latest().state.outcome==='cancelled');
  const count=latest().history[0].summary.messageCount;assert.ok(count>=3);
  await click('close');await waitFor(()=>latest().state.workerReaped&&latest().state.canStart);
  selectedName='Selected auth ACP';allowAuth=false;await click('start');await waitFor(()=>latest().state.workerReaped&&latest().state.phase==='failed');assert.equal(authReviews,1);
  allowAuth=true;await click('start');await waitFor(()=>latest().state.canSend);assert.equal(authReviews,2);
  assert.equal(latest().history[0].summary.messageCount,count);
  await click('close');await waitFor(()=>latest().state.workerReaped&&latest().state.canStart);
  assert.deepEqual(warnings,[]);
  assert.deepEqual(launchDetails,['Selected plain ACP','Selected plain ACP','Selected auth ACP','Selected auth ACP']);
  bridge.dispose();bridge=undefined;await client.dispose();client=undefined;
  // The actual native catalog SQLite is durable after daemon exit. Reopen
  // read-only creation scope and select the exact persisted catalog row.
  assert.ok((await readdir(configRoot)).includes('research-chats.sqlite3'));
  const readOnly=await canonicalNativeIndependentLaunch({executable,library},configRoot);
  reopened=await NativeIndependentAgentClient.connect(readOnly,{confirmLaunch:async()=>false,selectAuth:async()=>undefined});
  assert.equal(reopened.canCreate,false);const rows=await reopened.chats(),row=rows.chats.find(r=>r.id===chatId)!;
  assert.ok(row.workspaceReady&&row.messageCount===count);await reopened.selectChat(row);
  const saved=await reopened.status();assert.equal(saved.history[0].summary.messageCount,count);
  assert.ok(saved.history[0].chunks.every(c=>!c.text.includes(secret)));assert.equal(saved.state.canStart,true);
 }finally{bridge?.dispose();await client?.dispose();await reopened?.dispose();await rm(dir,{recursive:true,force:true})}
});


// Actual ACP peer that acknowledges receipt via a test-owned marker, but
// deliberately never streams text until cancelled. No network, credentials,
// or executable prompt content. The marker distinguishes a real in-flight
// turn from a valid cancellation of a queued turn before dispatch.
test('actual native ACP cancels after prompt receipt and before first output without replay',{skip:!process.env.LITSHOP_TEST_NATIVE_INDEPENDENT_DAEMON||!process.env.LITSHOP_TEST_NATIVE_INDEPENDENT_LIBRARY||process.platform!=='linux',timeout:90000},async()=>{
 const executable=await realpath(process.env.LITSHOP_TEST_NATIVE_INDEPENDENT_DAEMON!);
 assert.equal(path.basename(executable),'litshopd');
 assert.ok([0xef53,0x58465342,0x9123683e].includes((await statfs(os.tmpdir())).type>>>0));
 const dir=await mkdtemp(path.join(os.tmpdir(),'litshop-native-before-output-'));
 const library=path.join(dir,'library'),configRoot=path.join(dir,'config','litshop'),workspaceBase=path.join(dir,'chats'),peer=path.join(dir,'peer.py'),events=path.join(dir,'events');
 let client:NativeIndependentAgentClient|undefined;
 try{
  const emptyLibrary=await realpath(process.env.LITSHOP_TEST_NATIVE_INDEPENDENT_LIBRARY!);
  assert.deepEqual(await readdir(path.join(emptyLibrary,'units')),[]);
  assert.deepEqual(await readdir(path.join(emptyLibrary,'staging')),[]);
  assert.ok((await readdir(emptyLibrary)).every(f=>['units','staging','.writer.lock','index-projection.json','library.sqlite'].includes(f)));
  await cp(emptyLibrary,library,{recursive:true});await mkdir(configRoot,{recursive:true});await mkdir(workspaceBase);
  await writeFile(events,'',{mode:0o600});
  await writeFile(peer,`#!/usr/bin/python3
import json,sys
pending=None
sid="fixture-before-output"
def reply(id,result):
    print(json.dumps({"jsonrpc":"2.0","id":id,"result":result}),flush=True)
def event(name):
    with open(sys.argv[1],"a",encoding="utf-8") as f:
        f.write(name+"\\n")
for line in sys.stdin:
    req=json.loads(line); method=req.get("method"); id=req.get("id"); params=req.get("params",{})
    if method=="initialize":
        assert params["protocolVersion"]==1
        reply(id,{"protocolVersion":1,"agentCapabilities":{"sessionCapabilities":{"systemPrompt":{}}},"authMethods":[]})
    elif method=="session/new":
        assert not params.get("mcpServers")
        reply(id,{"sessionId":sid})
    elif method=="session/prompt":
        assert params["sessionId"]==sid and pending is None
        pending=id;event("prompt")
    elif method=="session/cancel":
        assert params["sessionId"]==sid and pending is not None
        event("cancel");reply(pending,{"stopReason":"cancelled"});pending=None
    elif method=="session/close":
        if id is not None: reply(id,{})
        break
    elif id is not None:
        print(json.dumps({"jsonrpc":"2.0","id":id,"error":{"code":-32601,"message":"Unsupported fixture method"}}),flush=True)
`,{mode:0o700});
  await writeFile(path.join(configRoot,'agent-profiles.json'),JSON.stringify({format_version:4,profiles:[{id:randomUUID(),revision:1,name:'Before output ACP fixture',program:peer,args:[events],cwd:null,environment_refs:[],timeout_seconds:15,context_budget:128000,enabled:true,research_access:'off',allow_library_scope:false,research_tools:[]}],default_id:null}),{mode:0o600});
  await writeFile(path.join(configRoot,'agent-profiles.json.lock'),'',{mode:0o600});
  client=await NativeIndependentAgentClient.connect(await canonicalNativeIndependentLaunch({executable,library},configRoot,workspaceBase),{confirmLaunch:async r=>{
   assert.equal(r.program,peer);assert.deepEqual(r.argv,[events]);assert.deepEqual(r.environmentRefs,[]);return true;
  },selectAuth:async()=>{throw Error('Fixture has no auth')}});
  await client.createChat();const choices=await client.profiles();assert.equal(choices.length,1);
  await client.status();await client.control('start',undefined,choices[0]);
  const waitFor=async(predicate:(snapshot:Awaited<ReturnType<NativeIndependentAgentClient['status']>>)=>boolean|Promise<boolean>)=>{
   for(let i=0;i<1200;i++){const snap=await client!.status();if(await predicate(snap))return snap;assert.equal(snap.state.archiveFailed,false);assert.notEqual(snap.state.phase,'failed');await delay(25)}
   throw Error('Before-output fixture deadline');
  };
  await waitFor(s=>s.state.canSend);const receipt=await client.control('send','single gated fixture turn');
  assert.ok(receipt.admittedTurn);
  const running=await waitFor(async s=>s.state.canStop&&await readFile(events,'utf8')==='prompt\n');
  assert.equal(running.state.phase,'running');assert.equal(running.state.activeText,undefined);
  assert.equal(running.state.previewTruncated,false);
  const stop=await client.control('stop');assert.equal(stop.applied,true);
  // No issued view remains after the single control. Never replay.
  await assert.rejects(client.control('stop'));
  const cancelled=await waitFor(s=>s.state.canSend&&s.state.outcome==='cancelled');
  assert.equal(cancelled.state.activeText,undefined);
  assert.equal(await readFile(events,'utf8'),'prompt\ncancel\n');
  assert.equal(cancelled.history[0].chunks.filter(c=>c.human&&c.text==='single gated fixture turn').length,1);
  await client.control('close');await waitFor(s=>s.state.workerReaped&&s.state.canStart);
  assert.equal(await readFile(events,'utf8'),'prompt\ncancel\n');
 }finally{await client?.dispose();await rm(dir,{recursive:true,force:true})}
});


test('native ordinary Stop during actual bridge poll reports definite non-admission, never auto-stops',{timeout:5000},async()=>{
 let state:NativeIndependentState={phase:'running',outcome:'unspecified',canStart:false,canSend:false,canStop:true,canClose:true,archiveFailed:false,workerReaped:false};
 const history=[{summary:{id:randomUUID(),revision:'1',title:'Ordinary',workspaceReady:true,messageCount:0},chunks:[]}];
 let reads=0,entered!:()=>void,release!:()=>void,published!:()=>void;
 const polling=new Promise<void>(r=>entered=r),hold=new Promise<void>(r=>release=r),fresh=new Promise<void>(r=>published=r);
 const controls:string[]=[],warnings:string[]=[],views:NativeIndependentView[]=[];
 const client:Pick<NativeIndependentAgentClient,'status'|'control'|'profiles'|'isClosed'>={isClosed:false,profiles:async()=>[],status:async()=>{if(++reads===2){entered();await hold}return {state,history}},control:async operation=>{controls.push(operation);state={...state,phase:'ready',outcome:'cancelled',canSend:true,canStop:false};return create(NativeIndependentControlResultSchema,{applied:true,historyPersisted:true})}};
 const bridge=new NativeIndependentBridge(client,'zh-CN',async()=>undefined,v=>{views.push(v);if(v.revision===2&&!v.busy)published()},w=>warnings.push(w));
 const stop=(revision:number)=>bridge.receive({version:1,type:'nativeChat.intent',revision,operation:'stop'});
 try{
  await bridge.receive({version:1,type:'nativeChat.ready'});assert.equal(views.at(-1)?.revision,1);
  await polling;await stop(1);assert.deepEqual(controls,[]);assert.deepEqual(warnings,[]);
  release();await fresh;assert.deepEqual(warnings,['stale']);assert.deepEqual(controls,[]);
  assert.equal(views.at(-1)?.state.canStop,true);await stop(2);assert.deepEqual(controls,['stop']);
  assert.equal(views.at(-1)?.state.canSend,true);assert.equal(views.at(-1)?.state.outcome,'cancelled');
 }finally{release();bridge.dispose()}
});

for(const phase of ['closed','failed'] as const)test(`terminal ${phase} retains polling until actual worker reap`,{timeout:5000},async()=>{
 const history=[{summary:{id:randomUUID(),revision:'1',title:'Ordinary',workspaceReady:true,messageCount:0},chunks:[]}];
 const terminal:NativeIndependentState={phase,outcome:phase==='failed'?'failed':'interrupted',canStart:false,canSend:false,canStop:false,canClose:false,archiveFailed:false,workerReaped:false};
 let reads=0;const controls:string[]=[],warnings:string[]=[],views:NativeIndependentView[]=[];
 let released!:()=>void;const reaped=new Promise<void>(r=>released=r);
 const client:Pick<NativeIndependentAgentClient,'status'|'control'|'profiles'|'isClosed'>={isClosed:false,profiles:async()=>[],status:async()=>({state:++reads===1?terminal:{...terminal,workerReaped:true,canStart:true},history}),control:async operation=>{controls.push(operation);throw Error('Unexpected control')}};
 const bridge=new NativeIndependentBridge(client,'zh-CN',async()=>undefined,v=>{views.push(v);if(v.state.workerReaped&&!v.busy)released()},w=>warnings.push(w));
 try{
  await bridge.receive({version:1,type:'nativeChat.ready'});assert.equal(views.at(-1)?.state.canStart,false);
  await reaped;assert.equal(views.at(-1)?.state.canStart,true);assert.equal(views.at(-1)?.state.workerReaped,true);
  await delay(350);assert.equal(reads,2);assert.deepEqual(controls,[]);assert.deepEqual(warnings,[]);
 }finally{bridge.dispose()}
});
