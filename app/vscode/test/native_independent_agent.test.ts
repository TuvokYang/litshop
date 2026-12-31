import {test} from 'node:test';
import assert from 'node:assert/strict';
import {mkdtemp,mkdir,writeFile,readFile,rm} from 'node:fs/promises';
import os from 'node:os';
import path from 'node:path';
import {canonicalNativeIndependentLaunch,NativeIndependentAgentClient} from '../src/native_independent_agent';
import {NativeIndependentBridge} from '../src/native_independent_bridge';
import {ApplicationClient,canonicalScope,PreviewAvailability} from '../src/rpc';
import type {NativeIndependentView} from '../../../ui/webview/src/native-independent-contract';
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
  assert.deepEqual(warnings,[]);assert.equal(await readFile(path.join(f.configRoot,'native-receipts'),'utf8'),'1:false\n1:true\n2:true\n3:true\n4:true\n');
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
