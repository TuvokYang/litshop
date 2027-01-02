import { TestBed } from '@angular/core/testing';
import { describe, expect, it, vi } from 'vitest';
import { BrowserReadHost } from '../../../../src/browser-host.js';
import type { LibraryIntent } from '../../../../src/library-contracts.js';
import type { ResearchSnapshot } from '../../../../src/contracts.js';
import { BROWSER_READ_HOST, ReadOnlyLibraryPort } from '../../core/read-only-library-port';
import { BROWSER_SELECTION_STORAGE, BrowserWorkbenchStore } from './browser-workbench-store';

const id='321e1794-9eeb-4f19-b41a-1aa1ac00c498',taskId='321e1794-9eeb-4f19-b41a-1aa1ac00c499';
const summary={id,title:'Actual private title',revision:'18446744073709551615'};
const project={id,name:'Actual project',generation:'3'};
const projectView:ResearchSnapshot={projectId:id,taskId:id,revision:8,taskTitle:project.name,status:'pending',
 todos:[],messages:[],canSend:false,canStop:false,canAttach:false,queueModes:[],queue:[],attachments:[],
 progress:{selection:'project',projectTitle:project.name,taskCounts:{done:0,total:1},todoCounts:{done:0,total:0},transcriptAvailable:false,canSelectTask:true,tasks:[{id:taskId,title:'Task',status:'pending',todoCounts:{done:0,total:0}}]}};
const libraryMessage={version:1,type:'library.snapshot',snapshot:{viewRevision:1,locale:'zh-CN',mode:'detail',items:[],selectedItemId:id,detail:{summary,creators:[],attachments:0,notes:0,annotations:0},canSelect:false,canSearch:false,hasMore:false,canReviewMetadata:false}};
const taskView={...projectView,taskId,progress:{...projectView.progress,selection:'task',canSelectTask:false}};
const wrap=(snapshot:unknown)=>({version:1,type:'research.snapshot',snapshot});
const cap={version:1,readOnly:true,library:true,libraryMetadataSearch:true,researchProgress:true,sealedResearchResultList:true};
function create(override?:(route:string,init:RequestInit|undefined)=>Promise<Response>|undefined,saved?:string){
 const requests:{route:string;body:unknown;signal?:AbortSignal|null}[]=[];
 const storage=new Map<string,string>();if(saved)storage.set('litshop-preview-selection-v1',saved);
 const transport:typeof fetch=async(input,init)=>{
  const url=String(input);expect(url).toMatch(/^\/api\/preview\//);expect(init?.credentials).toBe('omit');
  const route=url.slice('/api/preview/'.length),body=typeof init?.body==='string'?JSON.parse(init.body):undefined;
  requests.push({route,body,signal:init?.signal});
  const supplied=override?.(route,init);if(supplied)return supplied;
  switch(route){
   case 'capabilities':return Response.json(cap);
   case 'library':return Response.json({items:[summary],hasMore:false});
   case 'library/search':return Response.json({items:[],hasMore:false,query:body.query});
   case 'library/select':return Response.json(libraryMessage);
   case 'library/results':return Response.json({items:[],hasMore:false,examined:1,unverified:1});
   case 'research':return Response.json({projects:[project],hasMore:false});
   case 'research/select':return Response.json(wrap(projectView));
   case 'research/task':return Response.json(wrap(taskView));
   case 'clear':return Response.json({ok:true});
   default:throw Error('Unexpected preview route: '+route);
  }
 };
 TestBed.configureTestingModule({providers:[
  BrowserWorkbenchStore,ReadOnlyLibraryPort,{provide:BROWSER_READ_HOST,useValue:new BrowserReadHost(transport)},
  {provide:BROWSER_SELECTION_STORAGE,useValue:{getItem:(k:string)=>storage.get(k)??null,setItem:(k:string,v:string)=>storage.set(k,v),removeItem:(k:string)=>storage.delete(k)}},
 ]});
 return {store:TestBed.inject(BrowserWorkbenchStore),requests,storage};
}
describe('BrowserWorkbenchStore with actual bounded BrowserReadHost',()=>{
 it('uses exact read-only library protocol; stale controls cannot write or retarget; saves only opaque anchors',async()=>{
  const {store,requests,storage}=create();await store.start();
  const shown=store.libraryScopes()[0]!,message=shown.message;
  expect(message?.type).toBe('library.snapshot');if(message?.type!=='library.snapshot')throw Error('Missing projection');
  expect(message.snapshot.detail?.summary).toEqual(summary);
  expect([...storage.values()]).toEqual([JSON.stringify({mode:'library',itemId:id})]);
  const intent:LibraryIntent={version:1,type:'library.intent',expectedViewRevision:message.snapshot.viewRevision,requestId:'search-1',command:{kind:'search',query:'private search text'}};
  expect(store.libraryIntent(intent,shown.epoch)).toBe(true);
  await vi.waitFor(()=>expect(store.libraryStatus()).toBe('ready'));
  expect(store.libraryIntent(intent,shown.epoch)).toBe(false);
  expect(requests.find(r=>r.route==='library/search')?.body).toEqual({query:'private search text'});
  expect([...storage.values()].join('')).not.toContain('private search text');
  expect([...storage.values()].join('')).not.toContain(summary.title);
  store.openSealedResults();await vi.waitFor(()=>expect(store.libraryResult()).toEqual({root:true,unverified:1}));
  const next=store.libraryScopes()[0]!.message;
  expect(next?.type==='library.snapshot'&&next.snapshot.resultListing).toBe(true);
  expect(next?.type==='library.snapshot'&&next.snapshot.canSearch).toBe(false);
 });
 it('aborts stale requests when switching between live library and research modes; late library result ignored',async()=>{
  let release!:(response:Response)=>void;
  const late=new Promise<Response>(resolve=>release=resolve);
  let once=true;const {store,requests}=create(route=>{if(route==='library/select'&&once){once=false;return late;}return undefined;});
  const init=store.start();await vi.waitFor(()=>expect(requests.some(r=>r.route==='library/select')).toBe(true));
  await store.switchMode('research');expect(store.mode()).toBe('research');expect(store.projects()?.projects).toEqual([project]);
  expect(requests.find(r=>r.route==='clear')?.body).toEqual({view:'library'});
  expect(requests.find(r=>r.route==='library/select')?.signal?.aborted).toBe(true);
  release(Response.json(libraryMessage));await init;
  expect(store.libraryScopes()[0]!.message).toBeNull();expect(store.researchView()).toBe('none');
  await store.switchMode('library');expect(store.mode()).toBe('library');
 });
 it('revalidates project before task selection and does not briefly switch a retained task to the board on refresh',async()=>{
  let call=0,release!:(r:Response)=>void;
  const delayed=new Promise<Response>(resolve=>release=resolve);
  const {store,requests,storage}=create(route=>route==='research/task'&&++call===2?delayed:undefined,JSON.stringify({mode:'research'}));
  await store.start();expect(store.mode()).toBe('research');
  const p=store.projects()!.projects[0]!;await store.selectProject(p);
  expect(store.researchView()).toBe('board');
  await store.selectTask(taskId);expect(store.researchView()).toBe('task');
  const first=store.taskSnapshot();const pending=store.selectTask(taskId);
  await vi.waitFor(()=>expect(call).toBe(2));
  expect(store.researchView()).toBe('task');expect(store.taskSnapshot()).toBe(first);
  expect(store.busy()).toBe(true);
  release(Response.json(wrap(taskView)));await pending;
  expect(store.taskSnapshot()?.taskId).toBe(taskId);
  expect(requests.filter(r=>r.route==='research/task').map(r=>r.body)).toEqual([{projectId:id,taskId,revision:8},{projectId:id,taskId,revision:8}]);
  expect([...storage.values()]).toEqual([JSON.stringify({mode:'research',projectId:id,taskId})]);
  expect(store.sidebarIntent({epoch:store.sidebarProjection().epoch,kind:'create-chat'})).toBe(false);
  expect(requests.some(r=>r.route==='chats/create')).toBe(false);
 });
 it('polls the real board scope without remounting unchanged or freshly revised cards, and uses exact new authority',async()=>{
  let selects=0;
  const {store,requests}=create(route=>{
   if(route==='research/select'){selects++;return Promise.resolve(Response.json(wrap(selects>=3?{...projectView,revision:9}:projectView)));}
   return undefined;
  },JSON.stringify({mode:'research'}));
  await store.start();await store.selectProject(store.projects()!.projects[0]!);
  const original=store.projectSnapshot(),message=store.researchMessage(),row=store.project(),page=store.projects(),epoch=store.researchScopes()[0]!.epoch;
  expect(await store.pollBoard()).toBe(true);
  expect(store.projectSnapshot()).toBe(original);expect(store.researchMessage()).toBe(message);
  expect(store.project()).toBe(row);expect(store.projects()).toBe(page);
  expect(await store.pollBoard()).toBe(true);
  expect(store.projectSnapshot()?.revision).toBe(9);expect(store.researchScopes()[0]!.epoch).toBe(epoch);
  expect(store.researchView()).toBe('board');expect(store.project()).toBe(row);
  expect(store.researchIntent({version:1,type:'research.intent',projectId:id,taskId:id,requestId:'old',expectedRevision:8,command:{kind:'select_task',taskId}},epoch)).toBe(false);
  await store.selectTask(taskId);
  expect(requests.find(r=>r.route==='research/task')?.body).toEqual({projectId:id,taskId,revision:9});
 });
 it('an explicit task selection cancels an in-flight board poll; its late higher revision cannot retarget the pane',async()=>{
  let selects=0,release!:(r:Response)=>void;
  const delayed=new Promise<Response>(resolve=>release=resolve);
  const {store,requests}=create(route=>{
   if(route==='research/select'&&++selects===2)return delayed;
   return undefined;
  },JSON.stringify({mode:'research'}));
  await store.start();await store.selectProject(store.projects()!.projects[0]!);
  const poll=store.pollBoard();await vi.waitFor(()=>expect(selects).toBe(2));
  expect(store.busy()).toBe(false);
  await store.selectTask(taskId);const currentTask=store.taskSnapshot(),epoch=store.researchScopes()[0]!.epoch;
  expect(requests.filter(r=>r.route==='research/select')[1]?.signal?.aborted).toBe(true);
  release(Response.json(wrap({...projectView,revision:10})));
  expect(await poll).toBe(false);
  expect(store.researchView()).toBe('task');expect(store.taskSnapshot()).toBe(currentTask);
  expect(store.researchScopes()[0]!.epoch).toBe(epoch);expect(store.projectSnapshot()?.revision).toBe(8);
 });

});
