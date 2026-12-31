import test from 'node:test';import assert from 'node:assert/strict';import path from 'node:path';import os from 'node:os';import {mkdtemp,mkdir,writeFile,readFile,rm} from 'node:fs/promises';import {randomUUID} from 'node:crypto';import {create} from '@bufbuild/protobuf';
import {NativeResearchAgentClient,canonicalNativeResearchLaunch,type NativeResearchSelection} from '../src/native_research_agent';
import {NativeResearchBridge} from '../src/native_research_bridge';
import {NativeResearchWorkflowSchema} from '../../../crates/litshop-rpc/proto/generated/ts/litshop/application/v1/application_pb';
import type {NativeResearchView} from '../../../ui/webview/src/native-research-contract';
async function fixture(mode='normal'){
 const dir=await mkdtemp(path.join(os.tmpdir(),'litshop-native-research-')),library=path.join(dir,'library'),researchBase=path.join(dir,'research'),projectRoot=path.join(researchBase,'exact-study'),configRoot=path.join(dir,'litshop'),executable=path.join(dir,'litshopd');
 await mkdir(library);await mkdir(projectRoot,{recursive:true});await mkdir(configRoot);await writeFile(path.join(configRoot,'fixture-mode'),mode);await writeFile(executable,'#!'+process.execPath+'\nrequire('+JSON.stringify(path.join(__dirname,'native_research_peer.js'))+')\n',{mode:0o700});
 return {dir,configRoot,researchBase,launch:await canonicalNativeResearchLaunch({executable,library,researchBase},projectRoot,configRoot),project:{id:randomUUID(),generation:1n}};
}
const main:NativeResearchSelection={kind:'coordinator',title:'Research',role:'coordinator'};
const historical:NativeResearchSelection={kind:'manual',title:'Experiment',role:'verifier',taskId:randomUUID(),taskRevision:7n};
test('native owner lane: exact review, main admission pending archive, manual task history and reclaim without second daemon', {skip:process.platform==='win32'},async()=>{
 const f=await fixture();let c:NativeResearchAgentClient|undefined,b:NativeResearchBridge<any>|undefined;
 try{
  let approved=false,launches=0;
  c=await NativeResearchAgentClient.connect(f.launch,f.researchBase,f.project,{confirmLaunch:async r=>{launches++;assert.equal(r.launch!.profileName,'Reviewed Agent');assert.equal(r.launch!.executableSha256,'a'.repeat(64));assert.deepEqual(r.launch!.environmentRefs,['SERVICE_KEY']);assert.equal(r.launch!.osContained,false);return approved},chooseWorkflow:async()=>create(NativeResearchWorkflowSchema,{metadata:true,delegate:true}),readMainHistory:async()=>({messages:[],historyIssue:'unavailable'})});
  c.select(main);const views:NativeResearchView[]=[],warnings:string[]=[];
  const attach=()=>{b?.dispose();views.length=0;b=new NativeResearchBridge(c!,'zh-CN',async p=>p[0],async()=> '需要补充复现',v=>views.push(v),w=>warnings.push(w));};const latest=()=>views.at(-1)!;
  const click=async(op:string,text?:string,revision=latest().revision)=>b!.receive({version:1,type:'nativeResearch.intent',revision,operation:op,...(text!==undefined?{text}:{})});
  attach();await b!.receive({version:1,type:'nativeResearch.ready'});assert(latest().state.canStart);
  await b!.receive({version:1,type:'nativeResearch.intent',revision:latest().revision,operation:'start',approved:true});assert.equal(launches,0);
  await click('start');assert.equal(launches,1);assert(latest().state.canStart);approved=true;await click('start');assert.equal(launches,2);assert(latest().state.canSend);
  const stale=latest().revision;await click('send','Main conversation');assert(latest().state.canStop);assert.equal(latest().clearDraft,'Main conversation');assert(!c.isClosed);assert(!warnings.includes('archive-failed'));
  await click('send','stale replay',stale);await click('stop');assert(latest().state.canSend);
  b!.dispose();c.select(historical);attach();await b!.receive({version:1,type:'nativeResearch.ready'});await click('start');assert.equal(launches,3);assert(latest().state.canSend);assert(latest().state.canReclaim);
  await click('send','Manual follow-up');assert.equal(latest().messages[0]?.text,'Manual follow-up');await click('stop');assert.equal(latest().messages[1]?.text,'Saved follow-up answer');
  await click('reclaim');assert.equal(latest().state.reclaim,'consumed');assert(!latest().state.canReclaim);await click('close');assert(latest().state.workerReaped);
  const publicView=JSON.stringify(latest());assert(!publicView.includes('selectionId')&&!publicView.includes('sessionEpoch')&&!publicView.includes('SERVICE_KEY')&&!publicView.includes(f.configRoot)&&!publicView.includes(historical.taskId));
  b!.dispose();c.select(main);attach();await b!.receive({version:1,type:'nativeResearch.ready'});assert(latest().state.canSend);await click('close');assert(latest().state.workerReaped);
  assert.equal(await readFile(path.join(f.configRoot,'receipts'),'utf8'),'1:1:false\n1:1:true\n1:2:true\n1:3:true\n2:1:true\n2:2:true\n2:3:true\n2:5:true\n2:4:true\n1:4:true\n');
 }finally{b?.dispose();await c?.dispose();await rm(f.dir,{recursive:true,force:true})}
});
test('native owner lane rejects forged cross-project reverse review before any native prompt',{skip:process.platform==='win32'},async()=>{
 const f=await fixture('forged');let c:NativeResearchAgentClient|undefined;
 try{let launched=0;c=await NativeResearchAgentClient.connect(f.launch,f.researchBase,f.project,{confirmLaunch:async()=>{launched++;return true},chooseWorkflow:async()=>create(NativeResearchWorkflowSchema,{}),readMainHistory:async()=>({messages:[]})});c.select(main);const choices=await c.choices();await c.status();await assert.rejects(c.control('start',undefined,{...choices[0]}));await assert.rejects(c.control('start',undefined,choices[0]));assert.equal(launched,0);assert(c.isClosed);await assert.rejects(readFile(path.join(f.configRoot,'receipts')))}finally{await c?.dispose();await rm(f.dir,{recursive:true,force:true})}
});

test('classified actual connection failure is a bounded status, not an admitted prompt or automatic restart',{skip:process.platform==='win32'},async()=>{const f=await fixture('failed');let c:NativeResearchAgentClient|undefined;try{c=await NativeResearchAgentClient.connect(f.launch,f.researchBase,f.project,{confirmLaunch:async()=>true,chooseWorkflow:async()=>create(NativeResearchWorkflowSchema,{}),readMainHistory:async()=>({messages:[]})});c.select(main);const choices=await c.choices();await c.status();await c.control('start',undefined,choices[0]);const state=(await c.status()).state;assert.equal(state.phase,'failed');assert.equal(state.connectionFailure,'handshake');assert.equal(state.canSend,false);assert.equal(state.canStart,true);assert.equal(await readFile(path.join(f.configRoot,'receipts'),'utf8'),'1:1:true\n');assert(!c.isClosed)}finally{await c?.dispose();await rm(f.dir,{recursive:true,force:true})}});

test('native research EOF keeps sole owner until actual daemon exit without forced kill',{skip:process.platform==='win32'},async()=>{const f=await fixture('slow-exit');let c:NativeResearchAgentClient|undefined;const host={confirmLaunch:async()=>true,chooseWorkflow:async()=>create(NativeResearchWorkflowSchema,{}),readMainHistory:async()=>({messages:[]})};try{c=await NativeResearchAgentClient.connect(f.launch,f.researchBase,f.project,host);const closed=c.dispose();assert.equal(c.workerExited,false);await assert.rejects(NativeResearchAgentClient.connect(f.launch,f.researchBase,f.project,host));await closed;assert.equal(c.workerExited,true);const reopened=await NativeResearchAgentClient.connect(f.launch,f.researchBase,f.project,host);await reopened.dispose()}finally{await c?.dispose();await rm(f.dir,{recursive:true,force:true})}});

// Actual Rust fixture retains its independently initialized literature,
// scheduler and reviewed profiles while invoking this exact TS entry. No
// credentials, outside network or fixture imitation of the native RPC.
import {ApplicationClient,PreviewAvailability} from '../src/rpc';
import {readCoordinatorSnapshot} from '../src/coordinator_progress_model';
import {readCoordinatorHistorySnapshot} from '../src/coordinator_history_model';
const actual=process.env.LITSHOP_TEST_NATIVE_RESEARCH_DAEMON;
const delay=(ms:number)=>new Promise(r=>setTimeout(r,ms));
test('actual native research daemon runs main and manual ACP from VS Code exact owner transport',{skip:!actual,timeout:90000},async()=>{
 const env=(suffix:string)=>{const s=process.env['LITSHOP_TEST_NATIVE_RESEARCH_'+suffix];assert(s,'missing isolated Rust fixture field '+suffix);return s};
 const library=env('LIBRARY'),researchBase=env('BASE'),projectRoot=env('ROOT'),configRoot=env('CONFIG'),project={id:env('PROJECT'),generation:BigInt(env('GENERATION'))},taskId=env('TASK'),taskRevision=BigInt(env('TASK_REVISION')),reclaim=process.env.LITSHOP_TEST_NATIVE_RESEARCH_RECLAIM==='1';
 const launch=await canonicalNativeResearchLaunch({executable:actual!,library,researchBase},projectRoot,configRoot);
 let c:NativeResearchAgentClient|undefined,read:ApplicationClient|undefined;
 try{
  // Existing read-only Application RPC provides actual archived Coordinator
  // turns. It has no native owner capability and opens no scheduler writer.
  read=await ApplicationClient.connect({executable:actual!,library,researchBase,progressArchiveBase:configRoot},{preview:()=>PreviewAvailability.UNSUPPORTED});
  const projects=await read.studies();const selected=projects.projects.find(p=>p.id===project.id&&p.generation===project.generation);assert(selected,'exact fixture project');
  let allowed=false,launches=0;
  c=await NativeResearchAgentClient.connect(launch,researchBase,project,{
   confirmLaunch:async r=>{launches++;assert.equal(r.launch?.workspace,projectRoot);assert.equal(r.launch?.workingDirectory,undefined);assert.equal(r.launch?.osContained,false);return allowed},chooseWorkflow:async()=>create(NativeResearchWorkflowSchema,{delegate:reclaim}),
   readMainHistory:async status=>{
    const h=await read!.openResearchProgress(selected);try{const main=await readCoordinatorSnapshot(read!,h,Number(h.scope?.scheduleRevision));if(!main.main||main.main.conversationId!==status.conversationId)return {messages:[],historyIssue:'unavailable'};const history=await readCoordinatorHistorySnapshot(read!,h,main);return {title:main.main.title??main.main.name,summary:main.main.summary,messages:history.turns.flatMap(t=>[{human:true,text:t.userText,complete:true},...(t.assistantText===undefined?[]:[{human:false,text:t.assistantText,complete:true}])]),...(history.availability==='available'?{}:{historyIssue:history.availability})}}finally{await read!.releaseResearchProgress(h)}
   }
  });
  const wait=async(predicate:(s:Awaited<ReturnType<NativeResearchAgentClient['status']>>)=>boolean)=>{for(let i=0;i<200;i++){const s=await c!.status();if(predicate(s))return s;await delay(100)}throw Error('actual native research state deadline')};
  const start=async(name:string)=>{const choices=await c!.choices(),choice=choices.find(p=>p.name===name);assert(choice,`real fixture profile ${name}`);await c!.status();return c!.control('start',undefined,choice)};
  c.select({kind:'coordinator',title:selected.name,role:'coordinator'});await assert.rejects(start(reclaim?'Reclaim fixture Coordinator':'Native synthetic ACP'));assert.equal(launches,1);allowed=true;await start(reclaim?'Reclaim fixture Coordinator':'Native synthetic ACP');await wait(s=>s.state.canSend);
  if(!reclaim){const sent=await c.control('send','Synthetic main message');assert(sent.applied&&sent.historyPending&&!sent.historyPersisted);await wait(s=>s.state.canStop);await c.control('stop');await wait(s=>s.state.canSend);const stored=await wait(s=>s.messages.some(m=>m.human&&m.text==='Synthetic main message'));assert(stored.messages.some(m=>m.human&&m.text==='Synthetic main message'));}
  c.select({kind:'manual',title:'Terminal fixture',role:'verifier',taskId,taskRevision});await start('Native synthetic ACP');await wait(s=>s.state.canSend);
  const text='Synthetic manual persisted';const receipt=await c.control('send',text);assert(receipt.applied&&receipt.historyPersisted&&receipt.admittedTurn);const stored=await wait(s=>s.state.canSend&&s.messages.some(m=>m.human&&m.text===text)&&s.messages.some(m=>!m.human));assert(stored.messages.length>=2);
  if(reclaim){await wait(s=>s.state.canReclaim);const r=await c.control('reclaim','Review terminal evidence');assert(r.applied&&r.reclaimId);const result=await wait(s=>s.state.reclaim==='consumed'&&s.state.workerReaped);assert(!result.state.canStart&&!result.state.canSend);}else{await c.control('close');await wait(s=>s.state.workerReaped);await start('Native synthetic ACP');const reopened=await wait(s=>s.state.canSend);assert(reopened.messages.some(m=>m.human&&m.text===text));await c.control('close');await wait(s=>s.state.workerReaped)}
  c.select({kind:'coordinator',title:selected.name,role:'coordinator'});await wait(s=>s.state.canClose);await c.control('close');await wait(s=>s.state.workerReaped);
  await c.dispose();await c.whenExited();assert(c.workerExited);
 }finally{await c?.dispose();await c?.whenExited();await read?.dispose()}
});
