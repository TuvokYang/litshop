import {TestBed} from '@angular/core/testing';
import {inject} from '@angular/core';
import {COMPOSITION_BUFFER_MODE} from '@angular/forms';
import {afterEach,describe,expect,it,vi} from 'vitest';
import {decodeNativeTaskSnapshot,nativeTaskSnapshotAdvances,nativeTaskSnapshotWitness,nativeTaskConfigurationChoice,type NativeTaskSelection,type NativeTaskSnapshot,type NativeTaskProjection,type NativeTaskDisplay,type NativeTaskCapabilityDirectory,type NativeTaskConfiguration} from './native-task-port';
import {NativeTaskTransport} from './native-task-transport';
import {NativeTaskComposer} from './native-task-composer';
import {NativeTaskOwnerService,NATIVE_TASK_OWNER,nativeTaskSelectionFromResearch,preparePrivateNativeTaskOwner,type NativeTaskRefreshReason,type TaskReadFenceHost} from './native-task-owner-service';
import {NativeReadHost} from '../native-read-host';
import {NativeReaderStore,NATIVE_READER_OWNER_PORT} from '../../native-reader';
import {BrowserWorkbenchStore,BROWSER_SELECTION_STORAGE} from '../../browser-workbench/browser-workbench-store';
import {BROWSER_READ_HOST,ReadOnlyLibraryPort} from '../../../core/read-only-library-port';
import {BrowserReadHost} from '../../../../../src/browser-host.js';
import type {ResearchSnapshot} from '../../../../../src/contracts.js';
const projectId='10000000-0000-4000-8000-000000000001',taskId='10000000-0000-4000-8000-000000000002',chatId='10000000-0000-4000-8000-000000000003';
const task:NativeTaskSelection={kind:'task',projectId,generation:'4',viewRevision:8,taskId,taskRevision:'7'};
const chat:NativeTaskSelection={kind:'independent',chatId,catalogRevision:'9'};
const main:NativeTaskSelection={kind:'coordinator',projectId,generation:'4',viewRevision:8,conversationId:'10000000-0000-4000-8000-000000000004',mainRevision:'6'};
const offerA='10000000-0000-4000-8000-00000000000a',offerB='10000000-0000-4000-8000-00000000000b';
function snap(selection:NativeTaskSelection=task,revision=1,rights:Partial<NativeTaskProjection>={}):NativeTaskSnapshot{return {
 version:1,type:'nativeOwner.snapshot',selection,projection:{revision,kind:selection.kind==='task'?'manual':selection.kind,canConnect:false,canSend:true,canStop:false,canClose:true,canReviewTask:false,canCancelTask:false,...rights}
};}
function display(revision=1,runtimeRevision='10',extra:Partial<NativeTaskDisplay>={}):NativeTaskDisplay{return {
 revision,runtimeRevision,model:'Owned model 1',thinking:'High',context:{used:1500,size:4000,tools:200,conversation:1000,systemPrompt:150,mcp:100,unclassified:50},
 rounds:3,toolCalls:4,averageWallTps:42.125,capabilities:{text:true,image:true,embeddedResource:false,audio:true},cacheWarning:true,...extra
};}
function shown(selection:NativeTaskSelection=task,revision=1,telemetry=display(revision),rights:Partial<NativeTaskProjection>={}):NativeTaskSnapshot{return {...snap(selection,revision,rights),display:telemetry};}
function directory(revision=1,observation=1):NativeTaskCapabilityDirectory{return {revision,observation,rows:[
 {kind:'mcp',title:'Paper search',description:'Reviewed search tool',loaded:true},
 {kind:'subagent',title:'Literature reviewer',description:'Read and verify citations',loaded:false},
 {kind:'skill',title:'Citation check',description:'Frozen citation checking skill',loaded:false},
 {kind:'workflow',title:'Research review',description:'Workspace research review',loaded:true}
]};}
function withDirectory(base:NativeTaskSnapshot=snap(),data:NativeTaskCapabilityDirectory=directory(base.projection.revision)):NativeTaskSnapshot{return {...base,capabilityDirectory:data};}
function configuration(revision=1,modelSelected=1,thinkingSelected=1):NativeTaskConfiguration{
 const modelLabels=['GPT 6.3','Claude Sonnet'],thinkingLabels=['High','Low'];
 return {revision,groups:[
  {kind:'model',currentLabel:modelLabels[modelSelected-1]!,choices:modelLabels.map((label,i)=>({slot:i+1,label,selected:i+1===modelSelected}))},
  {kind:'thinking',currentLabel:thinkingLabels[thinkingSelected-1]!,choices:thinkingLabels.map((label,i)=>({slot:i+1,label,selected:i+1===thinkingSelected}))}
 ]};
}
function configured(revision=1,modelSelected=1,thinkingSelected=1):NativeTaskSnapshot{
 const cfg=configuration(revision,modelSelected,thinkingSelected);
 return {...shown(chat,revision,display(revision,String(revision),{model:cfg.groups[0]!.currentLabel,thinking:cfg.groups[1]!.currentLabel})),configuration:cfg};
}
const tick=async()=>{await Promise.resolve();await Promise.resolve();await Promise.resolve();};
function harness(actualHost?:TaskReadFenceHost){
 const sent:unknown[]=[],refresh:NativeTaskRefreshReason[]=[],listeners=new Set<(e:{data:unknown})=>void>();
 let gesture=false,release=false,hook:(()=>((id:string|undefined)=>void)|undefined)|undefined,current=true;
 const channel={postMessage:(m:unknown)=>sent.push(m),addEventListener:(_type:'message',fn:(e:{data:unknown})=>void)=>listeners.add(fn),removeEventListener:(_type:'message',fn:(e:{data:unknown})=>void)=>listeners.delete(fn)};
 let service!:NativeTaskOwnerService;
 const transport=new NativeTaskTransport(channel,(edge,snapshot)=>service.onTransportEdge(edge,snapshot),()=>gesture,undefined,1000);
 service=new NativeTaskOwnerService(transport,actualHost??{bindNativeTaskReadFence:f=>{hook=f;return()=>{hook=undefined;release=true;};}},reason=>refresh.push(reason));
 service.setLocale('en-US');
 const emit=(type:string,extra:Record<string,unknown>={})=>{for(const fn of [...listeners])fn({data:{version:1,type:'workbench.task.'+type,...extra}})};
 const trusted=<T>(f:()=>T):T=>{gesture=true;try{return f();}finally{gesture=false;}};
 const read=(id:string|undefined)=>{const finish=hook?.();if(!finish)return false;finish(id);return true;};
 const active=()=>current;
 const replaceRead=()=>{current=false;};const restoreRead=()=>{current=true;};
 const present=(selection:NativeTaskSelection,permit?:object)=>service.presentVerified(service.epoch(),selection,permit,active);
 async function passive(selection:NativeTaskSelection,native:NativeTaskSnapshot,offer=offerA){
  expect(read(offer)).toBe(true);emit('offered',{selection,offerId:offer});
  emit('snapshot',{requestId:null,snapshot:native});expect(await present(selection)).toBe(true);
 }
 return {service,transport,sent,refresh,emit,trusted,read,present,passive,replaceRead,restoreRead,active,release:()=>release,listenerCount:()=>listeners.size};
}
const owned=new Set<NativeTaskOwnerService>();
function testOwner(){const h=harness();owned.add(h.service);return h;}
afterEach(()=>{for(const o of owned)o.dispose();owned.clear();TestBed.resetTestingModule();vi.useRealTimers();});
describe('Exact native display sibling wire schema',()=>{
 it('validates optional Rust display with zero counts/nonnegative revision and complete context split; rejects excess/raw model profile',()=>{
  const valid=shown(task,1,display(1,'0',{rounds:0,toolCalls:0,averageWallTps:0}));
  expect(decodeNativeTaskSnapshot(valid)).toEqual(valid);
  expect(Object.keys(decodeNativeTaskSnapshot(valid)!.projection)).toHaveLength(8);
  expect(decodeNativeTaskSnapshot(shown(task,2,display(2,'18446744073709551615',{context:{used:5000,size:1000}})))?.display?.context?.used).toBe(5000);
  for(const patch of [
   {revision:2},{runtimeRevision:'01'},{runtimeRevision:'18446744073709551616'},{runtimeRevision:'-1'},{model:'sk-not-for-model'},{model:'Vendor sk-not-for-model'},{model:'12345678-1234-1234-1234-123456789abc'},
   {model:'x'.repeat(97)},{model:'界'.repeat(33)},{model:'/private/profile/path'},{thinking:' high '},{rounds:1.2},{toolCalls:-1},{averageWallTps:Infinity},{averageWallTps:Number.MAX_SAFE_INTEGER+1},
   {modelProfile:'PRIVATE'},{cacheWarning:'true'},{capabilities:{text:true,image:true,embeddedResource:false,audio:true,execute:true}},
   {context:{used:100,size:0}},{context:{used:100,size:101,tools:10}},{context:{used:100,size:101,unclassified:100}},{context:{used:100,size:101,tools:5,unclassified:90}},{context:{used:100,size:101,unclassified:100,secret:1}},
  ])expect(decodeNativeTaskSnapshot({...valid,display:{...valid.display,...patch}})).toBeUndefined();
  expect(decodeNativeTaskSnapshot({...valid,display:null})).toBeUndefined();
  expect(decodeNativeTaskSnapshot({...valid,projection:{...valid.projection,display:valid.display}})).toBeUndefined();
  expect(decodeNativeTaskSnapshot(shown(task,1,display(),{kind:'pending_task',canSend:false,canClose:false}))).toBeUndefined();
  expect(decodeNativeTaskSnapshot(shown(task,1,display(),{canConnect:true,canSend:false,canClose:false}))).toBeUndefined();
  expect(decodeNativeTaskSnapshot(snap(task))).toEqual(snap(task));
 });
 it('compares monotonically on unchanged selection/action rights; never accepts same-runtime divergent display',()=>{
  const first=shown();
  expect(nativeTaskSnapshotAdvances(first,shown(task,1,display(1,'11',{rounds:4})))).toBe(true);
  expect(nativeTaskSnapshotAdvances(first,shown(task,1,display(1,'9')))).toBe(false);
  expect(nativeTaskSnapshotAdvances(first,shown(task,1,display(1,'10',{rounds:4})))).toBe(false);
  expect(nativeTaskSnapshotAdvances(first,shown(task,1,display(1,'11'),{canSend:false,canStop:true}))).toBe(false);
  expect(nativeTaskSnapshotAdvances(first,shown(task,2,display(2,'9')))).toBe(true); // a new action may refer to a new runtime
  expect(nativeTaskSnapshotAdvances(first,shown(task,2,display(2,'10')))).toBe(true);
  expect(nativeTaskSnapshotAdvances(first,snap(task,1))).toBe(true);
  const witness=nativeTaskSnapshotWitness(first,snap(task,1));
  expect(nativeTaskSnapshotAdvances(witness,shown(task,1,display(1,'9')))).toBe(false);
  expect(nativeTaskSnapshotAdvances(witness,shown(task,1,display(1,'11')))).toBe(true);
  expect(nativeTaskSnapshotAdvances(first,snap(task,2))).toBe(true);
  expect(nativeTaskSnapshotAdvances(first,shown(chat,2,display(2,'0')))).toBe(true);
 });
});
describe('Exact frozen capability directory wire',()=>{
 it('allows the real read-only running attempt directory, bounded rows, no profile/schema/permission/path or global defaults',()=>{
  const running=snap(task,1,{kind:'running_task',canSend:false,canStop:false,canClose:false}),valid=withDirectory(running);
  expect(decodeNativeTaskSnapshot(valid)).toEqual(valid);expect(Object.keys(valid.projection)).toHaveLength(8);
  expect(decodeNativeTaskSnapshot(withDirectory(running,{revision:1,observation:1,rows:[]}))?.capabilityDirectory?.rows).toEqual([]);
  expect(decodeNativeTaskSnapshot(withDirectory(snap(task,1,{kind:'pending_task',canSend:false,canStop:false,canClose:false})))).toBeUndefined();
  expect(decodeNativeTaskSnapshot(withDirectory(snap(chat,1,{canConnect:true,canSend:false,canClose:false})))).toBeUndefined();
  for(const patch of [{revision:2},{observation:0},{observation:Number.MAX_SAFE_INTEGER+1},{profile:'private'},{rows:Array(1153).fill(directory().rows[0])},{rows:Array(65).fill({kind:'skill',title:'a'.repeat(1024),description:'b'.repeat(1024),loaded:false})}]){
   expect(decodeNativeTaskSnapshot({...valid,capabilityDirectory:{...valid.capabilityDirectory,...patch}})).toBeUndefined();
  }
  for(const patch of [{title:''},{description:'x'.repeat(1025)},{description:'/home/private'},{description:'C:\\Users\\private'},{description:'sk-proj-Synthetic0123456789TokenSecret'},{description:'abc\u202edef'},{kind:'tool'},{loaded:1},{permission:true},{profileId:'private'},{schema:{}},{path:'private'}]){
   expect(decodeNativeTaskSnapshot({...valid,capabilityDirectory:{...valid.capabilityDirectory,rows:[{...directory().rows[0],...patch}]}})).toBeUndefined();
  }
 });
 it('withdraws visible rows while retaining observation floor and unchanged action authority',()=>{
  const first=withDirectory(snap(),directory(1,4)),later=withDirectory(snap(),directory(1,5));
  expect(nativeTaskSnapshotAdvances(first,later)).toBe(true);
  expect(nativeTaskSnapshotAdvances(later,first)).toBe(false);
  expect(nativeTaskSnapshotAdvances(later,snap())).toBe(true);
  const witness=nativeTaskSnapshotWitness(later,snap());
  expect(nativeTaskSnapshotAdvances(witness,first)).toBe(false);
  expect(nativeTaskSnapshotAdvances(witness,withDirectory(snap(task,1,{canSend:false,canStop:true}),directory(1,6)))).toBe(false);
  expect(nativeTaskSnapshotAdvances(witness,withDirectory(snap(),{...directory(1,5),rows:[]}))).toBe(false);
  expect(nativeTaskSnapshotAdvances(witness,withDirectory(snap(),{...directory(1,6),rows:[]}))).toBe(true);
 });
});
describe('Independent-only exact provider choice wire',()=>{
 it('accepts only bounded actually advertised independent group choices, not raw option IDs, selected value or research',()=>{
  const valid=configured();
  expect(decodeNativeTaskSnapshot(valid)).toEqual(valid);
  expect(nativeTaskConfigurationChoice(valid,'choose_model',2)).toBe(true);
  expect(nativeTaskConfigurationChoice(valid,'choose_thinking',2)).toBe(true);
  expect(nativeTaskConfigurationChoice(valid,'choose_model',1)).toBe(false);
  expect(nativeTaskConfigurationChoice(valid,'choose_model',3)).toBe(false);
  expect(decodeNativeTaskSnapshot({...shown(task),configuration:configuration()})).toBeUndefined();
  expect(decodeNativeTaskSnapshot({...snap(chat,1,{canConnect:true,canSend:false,canClose:false}),configuration:configuration()})).toBeUndefined();
  expect(decodeNativeTaskSnapshot({...snap(chat,1,{canSend:false,canStop:true}),configuration:configuration()})).toBeUndefined();
  for(const patch of [{revision:2},{profileId:'private'},{groups:[]},{groups:[...configuration().groups].reverse()}]){
   expect(decodeNativeTaskSnapshot({...valid,configuration:{...configuration(),...patch}})).toBeUndefined();
  }
  for(const patch of [{slot:1},{slot:'2'},{label:'GPT 6.3'},{label:'sk-proj-private'},{selected:true},{optionId:'private'},{value:'raw'},{provider:'secret'}]){
   const groups=configuration().groups.map(group=>({...group,choices:group.choices.map(choice=>({...choice}))}));
   const changed=[groups[0]!.choices[0],{...groups[0]!.choices[1],...patch}];
   expect(decodeNativeTaskSnapshot({...valid,configuration:{revision:1,groups:[{...groups[0],choices:changed},groups[1]]}})).toBeUndefined();
  }
 });
 it('requires new exact action revision for configuration choices while runtime display may independently advance',()=>{
  const first=configured(),changed=configured(1,2);
  expect(nativeTaskSnapshotAdvances(first,changed)).toBe(false);
  expect(nativeTaskSnapshotAdvances(first,configured(2,2))).toBe(true);
  expect(nativeTaskSnapshotAdvances(first,{...first,display:display(1,'2')})).toBe(true);
  const noChoice=shown(chat,1,display(1,'2'));
  expect(nativeTaskSnapshotAdvances(first,noChoice)).toBe(false);
  expect(nativeTaskSnapshotAdvances(noChoice,first)).toBe(false);
 });
});
describe('Private native task owner exact physical protocol',()=>{
 it('requires real trusted selection gesture + final successful header + exact offer; read/poll cannot select automatically',async()=>{
  const h=testOwner();expect(h.service.epoch()).toBeUndefined();expect(h.service.captureSelection(task)).toBeUndefined();
  h.emit('ready');const epoch=h.service.epoch();
  expect(h.service.captureSelection(task)).toBeUndefined();expect(h.read(undefined)).toBe(true);
  h.emit('offered',{selection:task,offerId:offerA});expect(await h.present(task)).toBe(false);expect(h.sent).toHaveLength(0);
  const permit=h.trusted(()=>h.service.captureSelection(task));expect(permit).toBeDefined();
  expect(h.read(offerB)).toBe(true);h.emit('offered',{selection:task,offerId:offerA});
  const pending=h.service.presentVerified(epoch,task,permit,h.active);await tick();expect(h.sent).toHaveLength(0);
  h.emit('offered',{selection:task,offerId:offerB});await tick();
  expect(h.sent).toEqual([{version:1,type:'workbench.task.select',requestId:1,offerId:offerB,payload:{version:1,type:'nativeOwner.select',selection:task}}]);
  expect(h.read(offerA)).toBe(false); // host overlap prevented
  h.emit('snapshot',{requestId:1,snapshot:snap(chat,1)});expect(h.transport.pending()).toBe(true);
  h.emit('snapshot',{requestId:1,snapshot:snap(task,1)});expect(await pending).toBe(true);
  expect(h.service.view().scope?.revision).toBe(1);expect(h.service.view().readOnly).toBe(false);
  expect(h.sent).toHaveLength(1);
  // Read-only refresh can recover a real already-selected snapshot, not
  // select/start a task again in the absence of a trusted permit.
  await h.passive(task,snap(task,2));expect(h.sent).toHaveLength(1);
  expect(await h.service.presentVerified(epoch!,task,permit,h.active)).toBe(true);expect(h.sent).toHaveLength(1);
 });
 it('uses the real NativeReadHost final response header, discards intermediate offers and fences overlapping native HTTP reads',async()=>{
  const attemptId='10000000-0000-4000-8000-000000000005',project={id:projectId,name:'Research',generation:'4'};
  const p={selection:'project' as const,projectTitle:'Research',projectGeneration:'4',taskCounts:{done:0,total:1},todoCounts:{done:0,total:0},transcriptAvailable:false,canSelectTask:true,tasks:[{id:taskId,title:'Task',status:'completed' as const,todoCounts:{done:0,total:0}}]};
  const board:ResearchSnapshot={projectId,taskId:projectId,revision:8,locale:'en-US',taskTitle:'Research',status:'pending',todos:[],messages:[],canSend:false,canStop:false,canAttach:false,queueModes:[],queue:[],attachments:[],progress:p};
  const selected:ResearchSnapshot={...board,taskId,progress:{...p,selection:'task',canSelectTask:false,taskRevision:'7',lastAttemptId:attemptId,attempts:[{id:attemptId,status:'completed',times:{}}]}};
  const history={projectId,generation:'4',viewRevision:8,taskId,attemptId,claimRevision:'7',availability:'available',totalTurns:1,hasMore:false,turns:[{index:0,startedMs:100,endedMs:200,outcome:'completed',profileName:'Configured model',userText:'Actual question',assistantText:'Actual response'}]};
  TestBed.configureTestingModule({providers:[NativeReaderStore,{provide:NATIVE_READER_OWNER_PORT,useValue:{postMessage:()=>{},subscribe:()=>()=>{}}}]});
  const requests:string[]=[];
  const fetcher:typeof fetch=async(input,init)=>{
    const route=String(input).slice('/api/preview/'.length);requests.push(route);
    expect(init?.credentials).toBe('omit');
    switch(route){
     case 'capabilities':return Response.json({version:1,readOnly:true,library:true,researchProgress:true,researchTaskHistory:true});
     case 'research':return Response.json({projects:[project],hasMore:false});
     case 'research/select':return Response.json({version:1,type:'research.snapshot',snapshot:board});
     case 'research/task':return Response.json({version:1,type:'research.snapshot',snapshot:selected},{headers:{'X-Litshop-Task-Offer':offerA}});
     case 'research/task-history':return Response.json(history,{headers:{'X-Litshop-Task-Offer':offerB}});
     default:throw Error('Unexpected native route');
    }
  };
  const host=new NativeReadHost(fetcher,TestBed.inject(NativeReaderStore)),h=harness(host);owned.add(h.service);h.emit('ready');
  await host.capabilities();const list=await host.projects();const scope=await host.selectProject(list.projects[0]!);
  const permit=h.trusted(()=>h.service.captureSelection(task));expect(permit).toBeDefined();
  const actual=await host.selectTask(project,scope,taskId);h.emit('offered',{selection:task,offerId:offerA});
  expect(await host.taskHistory(project,actual,attemptId)).toEqual(history);
  const witness=nativeTaskSelectionFromResearch(actual)!;expect(witness).toEqual(task);
  const pending=h.present(witness,permit);await tick();expect(h.sent).toHaveLength(0);
  h.emit('offered',{selection:task,offerId:offerB});await tick();
  expect(h.sent[0]).toMatchObject({type:'workbench.task.select',offerId:offerB,requestId:1});
  const count=requests.length;await expect(host.projects()).rejects.toBeDefined();expect(requests).toHaveLength(count);
  h.emit('snapshot',{requestId:1,snapshot:snap(task,1)});expect(await pending).toBe(true);
  expect(h.service.view().scope?.revision).toBe(1);expect(h.sent).toHaveLength(1);
  h.service.dispose();expect(await host.projects()).toEqual(list);expect(requests).toHaveLength(count+1);
 });
 it('installs private listener before Angular owner creation; only actual final ready/clear edge survives attachment',async()=>{
  const listeners=new Set<(e:{data:unknown})=>void>(),sent:unknown[]=[],events:string[]=[];
  const chrome={webview:{postMessage:(v:unknown)=>sent.push(v),addEventListener:(_type:string,fn:(e:{data:unknown})=>void)=>listeners.add(fn),removeEventListener:(_type:string,fn:(e:{data:unknown})=>void)=>listeners.delete(fn)}};
  const win={chrome,top:undefined as unknown};win.top=win;
  const doc={URL:'https://litshop.localhost/browser.html',addEventListener:()=>{},removeEventListener:()=>{}};
  const pre=preparePrivateNativeTaskOwner(win as unknown as Window,doc as unknown as Document)!;
  expect(listeners.size).toBe(1);const emit=(type:string,data:object={})=>{for(const fn of listeners)fn({data:{version:1,type:'workbench.task.'+type,...data}});};
  emit('ready');emit('offered',{selection:task,offerId:offerA});emit('snapshot',{requestId:null,snapshot:snap(task,99)});emit('clear');emit('ready');
  let fence:(()=>((id:string|undefined)=>void)|undefined)|undefined;
  const owner=pre.attach({bindNativeTaskReadFence:f=>{fence=f;return()=>{fence=undefined;};}},reason=>events.push(reason))!;owned.add(owner);
  expect(owner.epoch()).toBeDefined();expect(events).toEqual(['ready']);expect(owner.view().visible).toBe(false);expect(sent).toHaveLength(0);
  expect(pre.attach({bindNativeTaskReadFence:()=>()=>{}},()=>{})).toBeUndefined();
  fence!()!(offerA);
  // The pre-read offered and snapshot state was discarded, even with the
  // same public coordinate and offer ID. No pre-bootstrap capability replay.
  expect(await owner.presentVerified(owner.epoch(),task,undefined,()=>true)).toBe(false);
  expect(owner.view().canSend).toBe(false);expect(sent).toHaveLength(0);
  pre.dispose();expect(listeners.size).toBe(0);expect(fence).toBeUndefined();
  expect(preparePrivateNativeTaskOwner(win as unknown as Window,{...doc,URL:'http://localhost/browser.html'} as unknown as Document)).toBeUndefined();
  const second=preparePrivateNativeTaskOwner(win as unknown as Window,doc as unknown as Document)!;emit('ready');emit('clear');
  const final=second.attach({bindNativeTaskReadFence:()=>()=>{}},reason=>events.push(reason))!;owned.add(final);
  expect(final.epoch()).toBeUndefined();expect(events).toEqual(['ready']);second.dispose();expect(listeners.size).toBe(0);
 });
 it('locks every consumed revision, admits only correct receipt, preserves edited draft and refreshes read-only',async()=>{
  const h=testOwner();h.emit('ready');await h.passive(task,snap(task,1));
  const v=h.service.view();h.service.edit(v.local,'original');
  const call=h.trusted(()=>h.service.dispatch(v.scope,'send'));
  expect(h.sent[0]).toEqual({version:1,type:'workbench.task.intent',requestId:1,payload:{version:1,type:'nativeOwner.intent',revision:1,operation:'send',text:'original'}});
  expect(await h.trusted(()=>h.service.dispatch(v.scope,'send'))).toBe(false);expect(h.read(offerA)).toBe(false);
  h.service.edit(v.local,'new draft');
  h.emit('result',{requestId:1,receipt:{revision:1,outcome:'requested'}});expect(h.transport.pending()).toBe(true);
  h.emit('result',{requestId:1,receipt:{revision:1,outcome:'prompt_admitted'}});expect(await call).toBe(true);await tick();
  expect(h.service.view().draft).toBe('new draft');expect(h.refresh).toContain('refresh');
  await h.passive(task,snap(task,2,{canSend:false,canStop:true}));
  const stop=h.trusted(()=>h.service.dispatch(h.service.view().scope,'stop'));expect(h.sent[1]).toMatchObject({payload:{operation:'stop',revision:2}});
  h.emit('result',{requestId:2,receipt:{revision:2,outcome:'requested'}});expect(await stop).toBe(true);await tick();
  await h.passive(task,snap(task,3));
  const close=h.trusted(()=>h.service.dispatch(h.service.view().scope,'close'));expect(h.sent[2]).toMatchObject({payload:{operation:'close',revision:3}});
  h.emit('result',{requestId:3,receipt:{revision:3,outcome:'requested'}});expect(await close).toBe(true);
 });
 it('review-only Connect in independent/coordinator lanes is no-text and does not imply active actor or auto refresh',async()=>{
  const h=testOwner();h.emit('ready');
  const review={canConnect:true,canSend:false,canStop:false,canClose:false};
  await h.passive(chat,snap(chat,1,review));
  const v=h.service.view();h.service.edit(v.local,'private unsent draft');
  expect(await h.trusted(()=>h.service.dispatch(v.scope,'send'))).toBe(false);
  const call=h.trusted(()=>h.service.dispatch(v.scope,'connect'));
  expect(h.sent[0]).toEqual({version:1,type:'workbench.task.intent',requestId:1,payload:{version:1,type:'nativeOwner.intent',revision:1,operation:'connect'}});
  h.emit('result',{requestId:1,receipt:{revision:1,outcome:'prompt_admitted'}});expect(h.transport.pending()).toBe(true);
  h.emit('result',{requestId:1,receipt:{revision:1,outcome:'review_opened'}});expect(await call).toBe(true);await tick();
  expect(h.service.view().draft).toBe('private unsent draft');expect(h.service.view().canSend).toBe(false);expect(h.refresh).toEqual(['ready']);
  h.emit('clear');h.emit('ready');await h.passive(main,snap(main,2,review));
  expect(h.service.view().draft).toBe('');expect(h.service.view().canConnect).toBe(true);expect(h.sent).toHaveLength(1);
 });
 it('physical clear/dispose retires pending permit/receipt, no replay; pending/running scheduler tasks have no live control',async()=>{
  const h=testOwner();h.emit('ready');await h.passive(task,snap(task,1));h.service.edit(h.service.view().local,'retain this');
  const call=h.trusted(()=>h.service.dispatch(h.service.view().scope,'send'));h.emit('clear');expect(await call).toBe(false);
  const retiredEpoch=h.service.epoch();expect(retiredEpoch).toBeUndefined();h.emit('ready');
  h.emit('result',{requestId:1,receipt:{revision:1,outcome:'prompt_admitted'}});expect(h.sent).toHaveLength(1);
  await h.passive(task,snap(task,2,{kind:'running_task',canSend:false,canStop:false,canClose:false}));
  expect(h.service.view().draft).toBe('retain this');expect(h.service.view().sendEnabled).toBe(false);
  expect(h.service.view().canClose).toBe(false);expect(h.service.view().canConnect).toBe(false);
  expect(h.listenerCount()).toBe(1);h.service.dispose();expect(h.listenerCount()).toBe(0);expect(h.release()).toBe(true);expect(h.read(offerA)).toBe(false);
 });
 it('receives same-revision monotonic display updates without rearming consumed action or crossing current actor',async()=>{
  const h=testOwner();h.emit('ready');await h.passive(task,shown());
  const scope=h.service.view().scope,local=h.service.view().local;
  expect(h.service.view().model).toBe('Owned model 1');
  h.emit('snapshot',{requestId:null,snapshot:shown(task,1,display(1,'11',{model:'Updated model',rounds:5}))});
  expect(h.service.view().model).toBe('Updated model');expect(h.service.view().scope).toEqual(scope);expect(h.service.view().local).toEqual(local);
  h.emit('snapshot',{requestId:null,snapshot:shown(task,1,display(1,'10',{model:'Older model'}))});
  h.emit('snapshot',{requestId:null,snapshot:shown(task,1,display(1,'11',{model:'Different same runtime'}))});
  h.emit('snapshot',{requestId:null,snapshot:shown(task,1,display(1,'12'),{canSend:false,canStop:true})});
  expect(h.service.view().model).toBe('Updated model');
  expect(h.service.view().canStop).toBe(false);
  h.emit('snapshot',{requestId:null,snapshot:snap(task,1)});
  expect(h.service.view().model).toBe('—'); // telemetry retracted, action observation still exact
  h.emit('snapshot',{requestId:null,snapshot:shown(task,1,display(1,'10',{model:'Stale reappearance'}))});
  expect(h.service.view().model).toBe('—');
  h.emit('snapshot',{requestId:null,snapshot:shown(task,1,display(1,'12',{model:'Actual reappearance'}))});
  expect(h.service.view().model).toBe('Actual reappearance');
  h.service.edit(local,'one gesture');
  const pending=h.trusted(()=>h.service.dispatch(scope,'send'));
  h.emit('snapshot',{requestId:null,snapshot:shown(task,1,display(1,'12'))});
  expect(h.sent).toHaveLength(1);expect(h.service.view().sendEnabled).toBe(false);
  h.emit('result',{requestId:1,receipt:{revision:1,outcome:'prompt_admitted'}});expect(await pending).toBe(true);await tick();
  expect(h.service.view().model).toBe('—');expect(h.service.view().draft).toBe('');
  h.emit('snapshot',{requestId:null,snapshot:shown(task,1,display(1,'99'))});
  expect(h.service.view().model).toBe('—');
  expect(await h.trusted(()=>h.service.dispatch(scope,'send'))).toBe(false);
  expect(h.sent).toHaveLength(1);
  // A genuinely new action revision may be a freshly connected actor:
  // the native owner advances its action latch, not necessarily runtime counter.
  await h.passive(task,shown(task,2,display(2,'0',{model:'Current model'})),offerB);
  expect(h.service.view().model).toBe('Current model');
  h.emit('snapshot',{requestId:null,snapshot:shown(task,1,display(1,'99',{model:'Retired model'}))});
  expect(h.service.view().model).toBe('Current model');
  h.emit('clear');h.emit('ready');await h.passive(chat,shown(chat,3,display(3,'0',{model:'Chat model'})));
  expect(h.service.view().model).toBe('Chat model');expect(h.service.view().draft).toBe('');expect(h.sent).toHaveLength(1);
 });
 it('early same-revision retraction retains the runtime floor until the exact read is presented',async()=>{
  const h=testOwner();h.emit('ready');expect(h.read(offerA)).toBe(true);h.emit('offered',{selection:task,offerId:offerA});
  h.emit('snapshot',{requestId:null,snapshot:shown(task,1,display(1,'20'))});
  h.emit('snapshot',{requestId:null,snapshot:snap(task,1)});
  h.emit('snapshot',{requestId:null,snapshot:shown(task,1,display(1,'18',{model:'Stale early'}))});
  expect(await h.present(task)).toBe(true);expect(h.service.view().model).toBe('—');
  h.emit('snapshot',{requestId:null,snapshot:shown(task,1,display(1,'19',{model:'Stale late'}))});
  expect(h.service.view().model).toBe('—');
  h.emit('snapshot',{requestId:null,snapshot:shown(task,1,display(1,'21',{model:'Fresh late'}))});
  expect(h.service.view().model).toBe('Fresh late');expect(h.sent).toHaveLength(0);
 });
 it('trusted exact independent model and thinking choices send only displayed slot, one-use after receipt, preserve draft until real host status',async()=>{
  const h=testOwner();h.emit('ready');await h.passive(chat,configured());
  const scope=h.service.view().scope,local=h.service.view().local;
  h.service.edit(local,'Do not erase this draft');
  h.service.toggleConfiguration(scope,'model');expect(h.service.view().configOpen).toBe('model');
  const rejected=h.trusted(()=>h.service.selectConfiguration(scope,'model',1));expect(await rejected).toBe(false);expect(h.sent).toHaveLength(0);
  expect(await h.trusted(()=>h.service.selectConfiguration(scope,'model',3))).toBe(false);
  // A forged same-action changed list must be ignored, not silently select a different value.
  h.emit('snapshot',{requestId:null,snapshot:configured(1,2)});expect(h.service.view().model).toBe('GPT 6.3');
  const pending=h.trusted(()=>h.service.selectConfiguration(scope,'model',2));
  expect(h.sent).toEqual([{version:1,type:'workbench.task.intent',requestId:1,payload:{version:1,type:'nativeOwner.intent',revision:1,operation:'choose_model',choice:2}}]);
  expect(h.service.view().model).toBe('GPT 6.3');expect(h.service.view().modelChoice).toBeUndefined();
  expect(await h.trusted(()=>h.service.dispatch(scope,'choose_model',2))).toBe(false);
  h.emit('result',{requestId:1,receipt:{revision:1,outcome:'requested'}});expect(await pending).toBe(true);await tick();
  expect(h.service.view().draft).toBe('Do not erase this draft');expect(h.refresh).toContain('refresh');
  h.emit('snapshot',{requestId:null,snapshot:configured(1,2)});expect(h.service.view().model).not.toBe('Claude Sonnet');
  await h.passive(chat,configured(2,2));expect(h.service.view().model).toBe('Claude Sonnet');
  expect(h.service.view().draft).toBe('Do not erase this draft');
  h.service.toggleConfiguration(h.service.view().scope,'thinking');
  const second=h.trusted(()=>h.service.selectConfiguration(h.service.view().scope,'thinking',2));
  expect(h.sent[1]).toMatchObject({payload:{revision:2,operation:'choose_thinking',choice:2}});
  h.emit('result',{requestId:2,receipt:{revision:2,outcome:'requested'}});expect(await second).toBe(true);await tick();
  await h.passive(chat,configured(3,2,2));expect(h.service.view().thinking).toBe('Low');
  expect(h.service.view().draft).toBe('Do not erase this draft');expect(h.sent).toHaveLength(2);
 });
 it('derives task witness only from exact read projection, never scheduler project or fake live rights',()=>{
   const row:ResearchSnapshot={projectId,taskId,revision:8,locale:'en-US',taskTitle:'Actual task',status:'pending',todos:[],messages:[],canSend:false,canStop:false,canAttach:false,queueModes:[],queue:[],attachments:[],
    progress:{selection:'task',projectTitle:'Research',projectGeneration:'4',taskRevision:'7',taskCounts:{done:0,total:1},todoCounts:{done:0,total:0},transcriptAvailable:false}};
   expect(nativeTaskSelectionFromResearch(row)).toEqual(task);
   expect(nativeTaskSelectionFromResearch({...row,canSend:true})).toBeUndefined();
   expect(nativeTaskSelectionFromResearch({...row,taskId:projectId,progress:{...row.progress!,selection:'project',taskRevision:undefined}})).toBeUndefined();
 });
});
describe('Actual private owner capability observation',()=>{
 it('preserves directory floor through withdrawal while no directory modifies an action or crosses actors',async()=>{
  const h=testOwner();h.emit('ready');await h.passive(task,withDirectory(snap(),directory(1,4)));
  const scope=h.service.view().scope,owner=h.service.view().capabilityScope!.owner;
  expect(h.service.view().capabilityProjection?.rows.length).toBe(4);
  const next={...directory(1,5),rows:[{...directory().rows[0]!,title:'Current tool'}]};
  h.emit('snapshot',{requestId:null,snapshot:withDirectory(snap(),next)});
  expect(h.service.view().capabilityScope?.owner).toBe(owner);expect(h.service.view().capabilityProjection?.rows[0]?.title).toBe('Current tool');
  expect(h.service.view().scope).toEqual(scope);expect(h.sent).toHaveLength(0);
  h.emit('snapshot',{requestId:null,snapshot:snap()});expect(h.service.view().capabilityProjection).toBeUndefined();
  h.emit('snapshot',{requestId:null,snapshot:withDirectory(snap(),directory(1,4))});expect(h.service.view().capabilityProjection).toBeUndefined();
  h.emit('snapshot',{requestId:null,snapshot:withDirectory(snap(),{...directory(1,6),rows:[]})});
  expect(h.service.view().capabilityProjection?.rows).toEqual([]);expect(h.service.view().capabilityScope?.owner).not.toBe(owner);
  h.service.edit(h.service.view().local,'send exactly once');const pending=h.trusted(()=>h.service.dispatch(scope,'send'));
  h.emit('snapshot',{requestId:null,snapshot:withDirectory(snap(),directory(1,7))});
  expect(h.sent).toHaveLength(1);expect(h.service.view().sendEnabled).toBe(false);
  h.emit('result',{requestId:1,receipt:{revision:1,outcome:'prompt_admitted'}});expect(await pending).toBe(true);await tick();
  h.emit('snapshot',{requestId:null,snapshot:withDirectory(snap(),directory(1,8))});expect(h.service.view().capabilityProjection).toBeUndefined();
  await h.passive(chat,shown(chat,2,display(2,'1')));
  expect(h.service.view().capabilityProjection).toBeUndefined(); // modalities are not a directory
  expect(h.sent).toHaveLength(1);
 });
 it('renders real four-tab running-task directory with honest empty/unavailable and no grant, no live Send or Pause',async()=>{
  const h=testOwner();h.emit('ready');const running=snap(task,1,{kind:'running_task',canSend:false,canStop:false,canClose:false});
  await h.passive(task,withDirectory(running));
  TestBed.configureTestingModule({imports:[NativeTaskComposer],providers:[{provide:NATIVE_TASK_OWNER,useValue:h.service}]});
  const fixture=TestBed.createComponent(NativeTaskComposer),root:HTMLElement=fixture.nativeElement;
  fixture.detectChanges();await fixture.whenStable();fixture.detectChanges();
  root.querySelector<HTMLButtonElement>('[data-capability-trigger]')!.click();fixture.detectChanges();
  const body=()=>root.querySelector('[role="tabpanel"]')?.textContent??'';
  const tabs=()=>Array.from(root.querySelectorAll<HTMLButtonElement>('[role="tab"]'));
  expect(tabs().map(x=>x.textContent?.trim())).toEqual(['MCP','Subagent','Skills','Workflow']);
  expect(body()).toContain('Paper search');expect(body()).toContain('Loaded');
  tabs()[1]!.dispatchEvent(new MouseEvent('mouseenter'));fixture.detectChanges();expect(body()).toContain('Literature reviewer');expect(body()).toContain('Enabled');
  tabs()[2]!.click();fixture.detectChanges();expect(body()).toContain('Citation check');
  tabs()[3]!.click();fixture.detectChanges();expect(body()).toContain('Research review');expect(body()).toContain('Loaded');
  expect(root.querySelector<HTMLButtonElement>('button[aria-label="Send"]')?.disabled).toBe(true);
  expect(root.querySelector<HTMLButtonElement>('button[aria-label="Add attachment"]')?.disabled).toBe(true);
  expect(h.sent).toHaveLength(0);
  h.emit('snapshot',{requestId:null,snapshot:withDirectory(running,{...directory(1,2),rows:[]})});fixture.detectChanges();await fixture.whenStable();fixture.detectChanges();
  expect(body()).toContain('No enabled entries');
  h.emit('snapshot',{requestId:null,snapshot:running});fixture.detectChanges();await fixture.whenStable();fixture.detectChanges();
  expect(root.querySelector('[role="tabpanel"]')).toBeNull();
  root.querySelector<HTMLButtonElement>('[data-capability-trigger]')!.click();fixture.detectChanges();
  expect(body()).toContain('Capability list unavailable');
  expect(h.sent).toHaveLength(0);
 });
});
describe('Actual Angular native task composer',()=>{
 it('actual independent-only model dropdown has truthful selectable choices, preserves model tooltip and closes on user interaction',async()=>{
  const h=testOwner();h.emit('ready');await h.passive(chat,configured());
  TestBed.configureTestingModule({imports:[NativeTaskComposer],providers:[{provide:NATIVE_TASK_OWNER,useValue:h.service}]});
  const fixture=TestBed.createComponent(NativeTaskComposer),root:HTMLElement=fixture.nativeElement;
  fixture.detectChanges();await fixture.whenStable();fixture.detectChanges();
  const trigger=()=>root.querySelector<HTMLButtonElement>('[data-config-trigger="model"]')!;
  expect(trigger()?.textContent).toContain('GPT 6.3');
  expect(trigger().getAttribute('title')).toContain('Image：Supported');
  trigger().click();fixture.detectChanges();
  expect(trigger().getAttribute('aria-expanded')).toBe('true');
  const options=()=>Array.from(root.querySelectorAll<HTMLButtonElement>('[data-native-config="model"] [role="menuitemradio"]'));
  expect(options().map(x=>x.textContent?.trim())).toEqual(['GPT 6.3','Claude Sonnet']);
  expect(options()[0]?.disabled).toBe(true);expect(options()[0]?.getAttribute('aria-checked')).toBe('true');
  trigger().dispatchEvent(new KeyboardEvent('keydown',{key:'ArrowDown',bubbles:true}));expect(root.ownerDocument.activeElement).toBe(options()[1]);
  options()[1]!.dispatchEvent(new KeyboardEvent('keydown',{key:'Escape',bubbles:true}));fixture.detectChanges();expect(options()).toHaveLength(0);
  expect(root.ownerDocument.activeElement).toBe(trigger());
  trigger().click();fixture.detectChanges();
  root.querySelector('textarea')!.dispatchEvent(new MouseEvent('pointerdown',{bubbles:true}));fixture.detectChanges();
  expect(options()).toHaveLength(0);
  trigger().click();fixture.detectChanges();
  h.trusted(()=>options()[1]!.click());fixture.detectChanges();
  expect(h.sent[0]).toMatchObject({payload:{operation:'choose_model',revision:1,choice:2}});
  expect(root.querySelector('.native-model')?.textContent).toContain('GPT 6.3');
  h.emit('result',{requestId:1,receipt:{revision:1,outcome:'requested'}});await tick();
  await h.passive(chat,configured(2,2));fixture.detectChanges();await fixture.whenStable();fixture.detectChanges();
  expect(trigger().textContent).toContain('Claude Sonnet');
  await h.passive(task,shown(task,3,display(3)));fixture.detectChanges();await fixture.whenStable();fixture.detectChanges();
  expect(root.querySelector('[data-config-trigger="model"]')).toBeNull();expect(root.querySelector('.native-model')?.textContent).toContain('Owned model 1');
  expect(h.sent).toHaveLength(1);
 });
 it('renders exact live model/thinking/context/average speed and ring warning without treating modalities as permission',async()=>{
  const h=testOwner();h.emit('ready');await h.passive(task,shown());
  TestBed.configureTestingModule({imports:[NativeTaskComposer],providers:[{provide:NATIVE_TASK_OWNER,useValue:h.service}]});
  const fixture=TestBed.createComponent(NativeTaskComposer),root:HTMLElement=fixture.nativeElement;
  fixture.detectChanges();await fixture.whenStable();fixture.detectChanges();
  expect(root.querySelector('.native-model')?.textContent).toContain('Owned model 1');
  expect(root.querySelector('.native-model')?.getAttribute('title')).toContain('Image：Supported');
  expect(root.querySelector('.native-model')?.getAttribute('title')).toContain('Embedded documents：Not supported');
  expect(root.querySelector('.native-thinking')?.textContent).toContain('High');
  expect(root.querySelector('.toolbar-stats')?.textContent).toContain('Turns 3 · Tools 4 · Avg speed 42.13 TPS');
  expect(root.querySelector('.toolbar-right')?.textContent).toContain('—%');
  const ring=root.querySelector<HTMLElement>('.context-ring')!;
  expect(ring.classList.contains('unreported')).toBe(false);expect(ring.style.getPropertyValue('--ratio')).toBe('37.5');
  expect(root.querySelector('.toolbar-right .native-cache-warning')?.getAttribute('aria-label')).toContain('cache');
  expect(root.querySelector<HTMLButtonElement>('button[aria-label="Add attachment"]')?.disabled).toBe(true);
  expect(root.querySelector<HTMLButtonElement>('button[aria-label="Voice input"]')?.disabled).toBe(true);
  const area=root.querySelector('textarea');
  root.querySelector<HTMLButtonElement>('[data-native-usage] button')!.click();fixture.detectChanges();
  expect(root.querySelector('.usage-total')?.textContent).toContain('1.50k / 4.00k');
  expect(root.querySelector('.usage-popup')?.textContent).toContain('Other');
  expect(root.querySelector('.usage-popup')?.textContent).not.toContain('Owned model 1');
  h.emit('snapshot',{requestId:null,snapshot:shown(task,1,display(1,'11',{rounds:0,toolCalls:0,averageWallTps:0,context:{used:9000,size:4000},cacheWarning:false}))});
  fixture.detectChanges();await fixture.whenStable();fixture.detectChanges();
  expect(root.querySelector('textarea')).toBe(area);expect(root.querySelector('.native-cache-warning')).toBeNull();
  expect(ring.style.getPropertyValue('--ratio')).toBe('100');
  expect(root.querySelector('.toolbar-stats')?.textContent).toContain('Turns 0 · Tools 0 · Avg speed 0.00 TPS');
  expect(h.sent).toHaveLength(0);
  h.emit('clear');fixture.detectChanges();expect(root.querySelector('.context-ring')).toBeNull();
 });
 it('keeps same actor IME across the actual native read fence; exact action comes from fresh revision, old actor input cannot cross',async()=>{
  const h=testOwner();h.emit('ready');await h.passive(task,snap(task,1));
  TestBed.configureTestingModule({imports:[NativeTaskComposer],providers:[{provide:NATIVE_TASK_OWNER,useValue:h.service},{provide:COMPOSITION_BUFFER_MODE,useValue:true}]});
  const fixture=TestBed.createComponent(NativeTaskComposer),root:HTMLElement=fixture.nativeElement;
  const retained:ResearchSnapshot={projectId,taskId,revision:8,locale:'en-US',taskTitle:'Actual task',status:'pending',todos:[],messages:[],canSend:false,canStop:false,canAttach:false,queueModes:[],queue:[],attachments:[],
   progress:{selection:'task',projectTitle:'Research',projectGeneration:'4',taskRevision:'7',taskCounts:{done:0,total:1},todoCounts:{done:0,total:0},transcriptAvailable:false,execution:{coverage:'observed_only',startedAttempts:1,recordedAttempts:1,archivedPhysicalStarts:3,linkedPhysicalTurns:3,providerTurns:1,observedCallTurns:1,unreportedTurns:1,providerToolCalls:1,nativeToolCalls:1,distinctObservedToolCalls:2}}};
  fixture.componentRef.setInput('retainedSnapshot',retained);
  fixture.detectChanges();await fixture.whenStable();fixture.detectChanges();
  expect(root.querySelector('.research-composer-shell')).not.toBeNull();
  expect(root.querySelector('.toolbar-stats')?.textContent).toContain('Turns 3');
  expect(root.querySelector('.toolbar-stats')?.textContent).toContain('Tools 2');
  expect(root.querySelector('.context-ring.unreported')).not.toBeNull();
  expect(root.querySelector<HTMLButtonElement>('button[aria-label="Add attachment"]')?.disabled).toBe(true);
  const area=root.querySelector<HTMLTextAreaElement>('textarea')!;area.focus();area.dispatchEvent(new CompositionEvent('compositionstart',{bubbles:true}));
  h.replaceRead();expect(h.read(offerB)).toBe(true); // no DOM render: old input still has buffered IME
  area.value='中文';area.dispatchEvent(new CompositionEvent('compositionend',{data:'中文',bubbles:true}));
  expect(h.service.view().draft).toBe('中文');expect(h.sent).toHaveLength(0);
  h.restoreRead();h.emit('offered',{selection:task,offerId:offerB});h.emit('snapshot',{requestId:null,snapshot:snap(task,2)});
  expect(await h.present(task)).toBe(true);fixture.detectChanges();await fixture.whenStable();fixture.detectChanges();
  expect(root.querySelector('textarea')).toBe(area);expect(area.value).toBe('中文');
  h.trusted(()=>root.querySelector<HTMLButtonElement>('button[aria-label="Send"]')!.click());expect(h.sent[0]).toMatchObject({payload:{revision:2,operation:'send',text:'中文'}});
  h.emit('result',{requestId:1,receipt:{revision:2,outcome:'prompt_admitted'}});await tick();
  expect(h.service.view().draft).toBe('');
  area.dispatchEvent(new CompositionEvent('compositionstart',{bubbles:true}));
  const permit=h.trusted(()=>h.service.captureSelection(chat));expect(permit).toBeDefined();
  area.value='old draft';area.dispatchEvent(new CompositionEvent('compositionend',{data:'old draft',bubbles:true}));
  await h.passive(chat,snap(chat,3));fixture.detectChanges();await fixture.whenStable();fixture.detectChanges();
  const newArea=root.querySelector<HTMLTextAreaElement>('textarea')!;expect(newArea).not.toBe(area);expect(newArea.value).toBe('');expect(root.querySelector('.toolbar-stats')?.textContent).not.toContain('Turns 3');
  area.dispatchEvent(new Event('input',{bubbles:true}));expect(h.service.view().draft).toBe('');
 });
 it('real native input retains draft/caret and never lends textarea or outside keys to a configuration popup',async()=>{
  const h=testOwner();h.emit('ready');await h.passive(chat,configured());const count=h.sent.length;
  TestBed.configureTestingModule({imports:[NativeTaskComposer],providers:[{provide:NATIVE_TASK_OWNER,useValue:h.service}]});const f=TestBed.createComponent(NativeTaskComposer),root:HTMLElement=f.nativeElement;f.detectChanges();await f.whenStable();f.detectChanges();
  const area=root.querySelector('textarea')!,trigger=root.querySelector<HTMLButtonElement>('[data-config-trigger="model"]')!,usage=root.querySelector<HTMLButtonElement>('[data-native-usage] button')!;const popup=()=>root.querySelector('[data-native-config="model"] [role="menu"]');
  const key=(el:HTMLElement,k:string,composing=false)=>{const e=new KeyboardEvent('keydown',{key:k,bubbles:true,cancelable:true,isComposing:composing});el.dispatchEvent(e);return e;};
  area.value='中文 native draft';area.dispatchEvent(new Event('input',{bubbles:true}));f.detectChanges();await f.whenStable();trigger.click();f.detectChanges();area.focus();area.setSelectionRange(2,4);expect(popup()).not.toBeNull();
  for(const k of ['ArrowDown','ArrowUp','Home','End']){expect(key(area,k).defaultPrevented).toBe(false);expect(document.activeElement).toBe(area);}
  expect(key(area,'Escape',true).defaultPrevented).toBe(false);f.detectChanges();expect(popup()).not.toBeNull();
  const legacyIme=new KeyboardEvent('keydown',{key:'Escape',keyCode:229,bubbles:true,cancelable:true});area.dispatchEvent(legacyIme);expect(legacyIme.defaultPrevented).toBe(false);f.detectChanges();expect(popup()).not.toBeNull();
  expect(key(area,'Escape').defaultPrevented).toBe(true);f.detectChanges();expect(popup()).toBeNull();expect(document.activeElement).toBe(area);expect([area.selectionStart,area.selectionEnd]).toEqual([2,4]);expect(area.value).toBe('中文 native draft');
  trigger.click();f.detectChanges();const outside=document.createElement('input');document.body.append(outside);try{outside.focus();expect(key(outside,'Escape').defaultPrevented).toBe(false);f.detectChanges();expect(popup()).not.toBeNull();expect(document.activeElement).toBe(outside);outside.dispatchEvent(new Event('pointerdown',{bubbles:true,cancelable:true}));f.detectChanges();expect(popup()).toBeNull();expect(document.activeElement).toBe(outside);}finally{outside.remove();}
  usage.click();f.detectChanges();area.focus();area.setSelectionRange(2,4);expect(root.querySelector('.usage-popup')).not.toBeNull();expect(key(area,'Escape').defaultPrevented).toBe(true);f.detectChanges();expect(root.querySelector('.usage-popup')).toBeNull();expect(document.activeElement).toBe(area);expect([area.selectionStart,area.selectionEnd]).toEqual([2,4]);expect(h.sent).toHaveLength(count);
 });

});

describe('Actual BrowserWorkbenchStore private adapter and public read-only boundary',()=>{
 const attempt='10000000-0000-4000-8000-000000000005',project={id:projectId,name:'Research',generation:'4'};
 const board:ResearchSnapshot={projectId,taskId:projectId,revision:8,locale:'en-US',taskTitle:'Research',status:'pending',todos:[],messages:[],canSend:false,canStop:false,canAttach:false,queueModes:[],queue:[],attachments:[],
  progress:{selection:'project',projectTitle:'Research',projectGeneration:'4',taskCounts:{done:0,total:1},todoCounts:{done:0,total:0},transcriptAvailable:false,canSelectTask:true,tasks:[{id:taskId,title:'Task',status:'completed',todoCounts:{done:0,total:0}}]}};
 const selected:ResearchSnapshot={...board,taskId,progress:{...board.progress!,selection:'task',canSelectTask:false,taskRevision:'7',lastAttemptId:attempt,attempts:[{id:attempt,status:'completed',times:{}}]}};
 const history={projectId,generation:'4',viewRevision:8,taskId,attemptId:attempt,claimRevision:'7',availability:'available',totalTurns:1,hasMore:false,turns:[{index:0,startedMs:100,endedMs:200,outcome:'completed',profileName:'Actual model',userText:'Actual question',assistantText:'Actual answer'}]};
 function make(native:boolean){
  let h:ReturnType<typeof harness>|undefined,passiveNext=false;
  const calls:string[]=[];
  const fetcher:typeof fetch=async(input,init)=>{
   const route=String(input).slice('/api/preview/'.length);calls.push(route);expect(init?.credentials).toBe('omit');
   switch(route){
    case 'capabilities':return Response.json({version:1,readOnly:true,library:true,researchProgress:true,researchTaskHistory:true});
    case 'research':return Response.json({projects:[project],hasMore:false});
    case 'research/select':return Response.json({version:1,type:'research.snapshot',snapshot:board});
    case 'research/task':h?.emit('offered',{selection:task,offerId:offerA});return Response.json({version:1,type:'research.snapshot',snapshot:selected},{headers:{'X-Litshop-Task-Offer':offerA}});
    case 'research/task-history':
      if(passiveNext){h?.emit('offered',{selection:task,offerId:offerB});h?.emit('snapshot',{requestId:null,snapshot:snap(task,2)});}
      return Response.json(history,{headers:{'X-Litshop-Task-Offer':offerB}});
    default:throw Error('Unexpected actual owner-read route '+route);
   }
  };
  TestBed.configureTestingModule({providers:[
    BrowserWorkbenchStore,ReadOnlyLibraryPort,NativeReaderStore,{provide:NATIVE_READER_OWNER_PORT,useValue:{postMessage:()=>{},subscribe:()=>()=>{}}},
    {provide:BROWSER_SELECTION_STORAGE,useValue:{getItem:()=>JSON.stringify({mode:'research'}),setItem:()=>{},removeItem:()=>{}}},
    {provide:BROWSER_READ_HOST,useFactory:()=>native?new NativeReadHost(fetcher,inject(NativeReaderStore)):new BrowserReadHost(fetcher)},
    ...(native?[{provide:NATIVE_TASK_OWNER,useFactory:()=>{h=harness(inject(BROWSER_READ_HOST) as NativeReadHost);owned.add(h.service);return h.service;}}]:[]),
  ]});
  const store=TestBed.inject(BrowserWorkbenchStore);return {store,calls,get owner(){return h;},passive:()=>{passiveNext=true;}};
 }
 it('explicit task selection waits for the final actual history offer; read-only task refresh never sends select again',async()=>{
  const fixture=make(true),store=fixture.store,h=fixture.owner!;
  h.emit('ready');await store.start();await store.selectProject(store.projects()!.projects[0]!);
  expect(store.researchView()).toBe('board');expect(h.sent).toHaveLength(0);
  const activation=h.trusted(()=>store.selectTask(taskId));
  await vi.waitFor(()=>expect(fixture.calls).toContain('research/task-history'));
  expect(h.sent).toHaveLength(0);
  h.emit('offered',{selection:task,offerId:offerB});
  await vi.waitFor(()=>expect(h.sent[0]).toMatchObject({type:'workbench.task.select',requestId:1,offerId:offerB}));
  h.emit('snapshot',{requestId:1,snapshot:snap(task,1)});await activation;
  expect(store.researchView()).toBe('task');expect(h.service.view().scope?.revision).toBe(1);
  fixture.passive();await store.selectTask(taskId,false);
  expect(h.service.view().scope?.revision).toBe(2);expect(h.sent).toHaveLength(1);
 });
 it('ordinary HTTP read owner can display the same task history but has no live owner channel',async()=>{
  const {store,calls,owner}=make(false);expect(owner).toBeUndefined();
  await store.start();await store.selectProject(store.projects()!.projects[0]!);await store.selectTask(taskId);
  expect(store.researchView()).toBe('task');expect(calls).toContain('research/task-history');
  expect(store.taskSnapshot()?.canSend).toBe(false);expect(store.taskSnapshot()?.canStop).toBe(false);
  expect(TestBed.inject(NATIVE_TASK_OWNER,null)).toBeNull();
 });
});
