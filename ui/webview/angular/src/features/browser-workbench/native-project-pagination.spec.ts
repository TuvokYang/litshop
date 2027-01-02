import {TestBed} from '@angular/core/testing';
import {describe,expect,it,vi} from 'vitest';
import {BrowserReadHost} from '../../../../src/browser-host.js';
import type {ResearchSnapshot} from '../../../../src/contracts.js';
import {BROWSER_READ_HOST,ReadOnlyLibraryPort} from '../../core/read-only-library-port';
import {NativeReadHost} from '../native-workbench/native-read-host';
import {NATIVE_READER_OWNER_PORT,NativeReaderStore,type NativeReaderOwnerPort} from '../native-reader';
import {BROWSER_SELECTION_STORAGE,BrowserWorkbenchStore} from './browser-workbench-store';

const id=(n:number)=>'321e1794-9eeb-4f19-b41a-'+String(n).padStart(12,'0');
const first={id:id(1),name:'First research',generation:'2'},second={id:id(2),name:'Second research',generation:'3'},task=id(3);
const projectView:ResearchSnapshot={projectId:second.id,taskId:second.id,revision:8,taskTitle:second.name,status:'pending',todos:[],messages:[],
 canSend:false,canStop:false,canAttach:false,queueModes:[],queue:[],attachments:[],
 progress:{selection:'project',projectTitle:second.name,projectGeneration:second.generation,taskCounts:{done:0,total:1},todoCounts:{done:0,total:0},transcriptAvailable:false,canSelectTask:true,
 tasks:[{id:task,title:'Second page task',status:'pending',todoCounts:{done:0,total:0}}]}};
const taskView={...projectView,taskId:task,progress:{...projectView.progress,selection:'task',canSelectTask:false}};
const wrap=(snapshot:unknown)=>({version:1,type:'research.snapshot',snapshot});
function setup(native:boolean,delayPage?:number,settings=false){
 let rootReads=0,pageReads=0,currentToken:string|undefined,releasePage:((value:Response)=>void)|undefined;
 const requests:{route:string;body:unknown;signal?:AbortSignal|null}[]=[];
 const transport:typeof fetch=async(input,init)=>{
  const route=String(input).slice('/api/preview/'.length),body=typeof init?.body==='string'?JSON.parse(init.body):undefined;
  requests.push({route,body,signal:init?.signal});
  if(route==='capabilities')return Response.json({version:1,readOnly:true,library:true,researchProgress:true,...(native?{researchPagination:true,...(settings?{agentSettingsRead:true}:{})}:{})});
  if(route==='research'){rootReads++;currentToken=id(100+rootReads);return Response.json({projects:[first],hasMore:true,...(native?{nextToken:currentToken}:{})});}
  if(route==='research/page'){
   expect(body.token).toBe(currentToken);currentToken=undefined;pageReads++;
   if(pageReads===delayPage)return new Promise(resolve=>releasePage=resolve);
   return Response.json({projects:[second],hasMore:false});
  }
  if(route==='research/select'){expect(body).toEqual({projectId:second.id,generation:second.generation});return Response.json(wrap(projectView));}
  if(route==='research/task'){expect(body).toEqual({projectId:second.id,taskId:task,revision:8});return Response.json(wrap(taskView));}
  if(route==='clear')return Response.json({ok:true});
  throw Error('Unexpected route');
 };
 const port:NativeReaderOwnerPort={postMessage(){throw Error('No attachment open allowed');},subscribe(listener){listener({version:1,type:'workbench.reader.ready'});return()=>{};}};
 const storage=new Map<string,string>([['litshop-preview-selection-v1',JSON.stringify({mode:'research'})]]);
 TestBed.configureTestingModule({providers:[BrowserWorkbenchStore,ReadOnlyLibraryPort,NativeReaderStore,{provide:NATIVE_READER_OWNER_PORT,useValue:port},
  {provide:BROWSER_READ_HOST,useFactory:(reader:NativeReaderStore)=>native?new NativeReadHost(transport,reader):new BrowserReadHost(transport),deps:[NativeReaderStore]},
  {provide:BROWSER_SELECTION_STORAGE,useValue:{getItem:(k:string)=>storage.get(k)??null,setItem:(k:string,v:string)=>storage.set(k,v),removeItem:(k:string)=>storage.delete(k)}}]});
 return {store:TestBed.inject(BrowserWorkbenchStore),requests,storage,release:()=>releasePage?.(Response.json({projects:[second],hasMore:false}))};
}
async function secondPage(f:ReturnType<typeof setup>){
 await f.store.start();
 const p=f.store.sidebarProjection(),paging=p.projectPaging!;
 expect(paging.depth).toBe(0);expect(f.store.sidebarIntent({epoch:p.epoch,kind:'more-projects',depth:0,cursor:paging.nextToken!})).toBe(true);
 await vi.waitFor(()=>expect(f.store.projectPageDepth()).toBe(1));
 expect(f.store.projects()?.projects).toEqual([second]);expect(f.store.project()).toBeNull();
 await f.store.selectProject(f.store.projects()!.projects[0]!);
 expect(f.store.researchView()).toBe('board');
}
describe('native current-page research navigation using the actual read adapter',()=>{
 it('replaces current page, reissues second-page ordinal for real poll, keeps project and board identity, and uses fresh native tokens',async()=>{
  const f=setup(true);await secondPage(f);
  const epoch=f.store.researchScopes()[0]!.epoch,project=f.store.project(),snapshot=f.store.projectSnapshot();
  expect(await f.store.pollBoard()).toBe(true);
  expect(f.store.projectPageDepth()).toBe(1);expect(f.store.project()).toBe(project);expect(f.store.projectSnapshot()).toBe(snapshot);
  expect(f.store.researchScopes()[0]!.epoch).toBe(epoch);expect(f.store.projects()?.projects).toEqual([second]);
  expect(f.requests.filter(r=>r.route==='research/page').map(r=>r.body)).toEqual([{token:id(101)},{token:id(102)}]);
  // Manual refresh keeps the in-memory ordinal and selected exact project,
  // not a fake or stored continuation token.
  await f.store.refresh();
  expect(f.store.projectPageDepth()).toBe(1);expect(f.store.project()?.id).toBe(second.id);
  expect([...f.storage.values()]).toEqual([JSON.stringify({mode:'research',projectId:second.id})]);
  expect(f.requests.filter(r=>r.route==='research/page').map(r=>r.body)).toEqual([{token:id(101)},{token:id(102)},{token:id(103)}]);
  const proj=f.store.sidebarProjection();
  expect(f.store.sidebarIntent({epoch:proj.epoch,kind:'previous-projects',depth:1})).toBe(true);
  await vi.waitFor(()=>expect(f.store.projectPageDepth()).toBe(0));
  expect(f.store.projects()?.projects).toEqual([first]);expect(f.store.project()).toBeNull();expect(f.store.researchView()).toBe('none');
 });
 it('while second page poll is pending, task selection reissues fresh second-page authority; late poll cannot hide task',async()=>{
  const f=setup(true,2);await secondPage(f);
  const pending=f.store.pollBoard();
  await vi.waitFor(()=>expect(f.requests.filter(r=>r.route==='research/page')).toHaveLength(2));
  expect(f.store.busy()).toBe(false);
  const old=f.store.sidebarProjection();
  expect(f.store.sidebarIntent({epoch:old.epoch,kind:'select-task',project:f.store.project()!,taskId:task,viewRevision:8})).toBe(true);
  await vi.waitFor(()=>expect(f.store.researchView()).toBe('task'));
  expect(f.requests.filter(r=>r.route==='research/page')[1]?.signal?.aborted).toBe(true);
  f.release();expect(await pending).toBe(false);
  expect(f.store.projectPageDepth()).toBe(1);expect(f.store.taskSnapshot()?.taskId).toBe(task);
  expect(f.requests.filter(r=>r.route==='research/page').map(r=>r.body)).toEqual([{token:id(101)},{token:id(102)},{token:id(103)}]);
  expect(f.requests.find(r=>r.route==='research/task')?.body).toEqual({projectId:second.id,taskId:task,revision:8});
 });
 it('ordinary HTTP projection advertises only loaded records and cannot invoke the private page route',async()=>{
  const f=setup(false);await f.store.start();const p=f.store.sidebarProjection();
  expect(p.projectPaging).toBeUndefined();expect(p.projectPage?.hasMore).toBe(true);
  expect(f.store.sidebarIntent({epoch:p.epoch,kind:'more-projects',depth:0,cursor:id(101)})).toBe(false);
  expect(f.requests.some(r=>r.route==='research/page')).toBe(false);
 });
});


describe('private native settings lane',()=>{
 it('locks the current actor and pagination until the owned settings dismissal settles, never restores on physical clear',async()=>{
  const f=setup(true,undefined,true);await f.store.start();
  expect(f.store.beginSettingsRead()).toBe(true);expect(f.store.busy()).toBe(true);
  const before=f.requests.length,p=f.store.sidebarProjection();
  expect(f.store.sidebarIntent({epoch:p.epoch,kind:'more-projects',depth:0,cursor:p.projectPaging!.nextToken!})).toBe(false);
  await f.store.switchMode('library');expect(f.store.mode()).toBe('research');expect(f.requests).toHaveLength(before);
  f.store.finishSettingsRead(false);expect(f.store.busy()).toBe(false);expect(f.requests).toHaveLength(before);
  expect(f.store.beginSettingsRead()).toBe(true);f.store.finishSettingsRead(true);
  expect(f.store.busy()).toBe(false);expect(f.requests).toHaveLength(before);
 });
});
