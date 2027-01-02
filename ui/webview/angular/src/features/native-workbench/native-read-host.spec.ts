import {TestBed} from '@angular/core/testing';
import {describe,expect,it} from 'vitest';
import {BrowserReadHost} from '../../../../src/browser-host.js';
import {decodeLibraryHostMessage} from '../../../../src/library-contracts.js';
import type {ResearchSnapshot} from '../../../../src/contracts.js';
import {NATIVE_READER_OWNER_PORT,NativeReaderStore,type NativeReaderOwnerPort,type NativeReaderOpen} from '../native-reader';
import {NativeReadHost,connectPrivateNativeWorkbench} from './native-read-host';

const id=(n:number)=>'321e1794-9eeb-4f19-b41a-'+String(n).padStart(12,'0');
const row={id:id(1),title:'Paper',revision:'18446744073709551615'},row2={id:id(2),title:'Second',revision:'2'};
const project={id:id(3),name:'Project',generation:'3'},task=id(4),attempt=id(5),conversation=id(6),offer=id(7),owner=id(8),handle=id(9);
const libraryNext=id(10),projectNext=id(11),defaultHandle=id(12);
const caps={version:1,readOnly:true,library:true,researchProgress:true,libraryPagination:true,researchPagination:true,
 sealedResearchResultList:true,researchCoordinatorProgress:true,researchCoordinatorHistory:true,researchTaskHistory:true,researchEvidence:true};
const base:ResearchSnapshot={projectId:project.id,taskId:project.id,revision:8,taskTitle:project.name,status:'pending',todos:[],messages:[],
 canSend:false,canStop:false,canAttach:false,queueModes:[],queue:[],attachments:[],
 progress:{selection:'project',projectGeneration:project.generation,projectTitle:project.name,taskCounts:{done:0,total:1},todoCounts:{done:0,total:0},
 transcriptAvailable:false,canSelectTask:true,tasks:[{id:task,title:'Task',status:'pending',todoCounts:{done:0,total:0}}]}};
const taskView={...base,taskId:task,revision:9,progress:{...base.progress,selection:'task',canSelectTask:false,lastAttemptId:attempt,attempts:[{id:attempt,status:'completed',times:{createdMs:1}}]}};
const coord={projectId:project.id,generation:project.generation,viewRevision:8,main:{conversationId:conversation,revision:'7',phase:'closed',name:'Coordinator',todoCounts:{done:0,total:0},todos:[],delegations:[],hasMoreDelegations:false}};
const coordHistory={projectId:project.id,generation:project.generation,viewRevision:8,conversationId:conversation,mainRevision:'7',availability:'missing',totalTurns:0,turns:[],hasMore:false};
const taskHistory={projectId:project.id,generation:project.generation,viewRevision:9,taskId:task,attemptId:attempt,claimRevision:'8',availability:'available',totalTurns:1,turns:[{index:0,startedMs:100,endedMs:120,outcome:'completed',profileName:'actual',userText:'Validate method',assistantText:'actual reply'}],hasMore:false};
const evidence={projectId:project.id,generation:project.generation,viewRevision:8,selection:'references' as const,offset:0};
const wrap=(snapshot:unknown)=>({version:1,type:'research.snapshot',snapshot});
const detail={version:1,type:'library.snapshot',snapshot:{viewRevision:8,locale:'en-US',mode:'detail',items:[],selectedItemId:row.id,detail:{summary:row,creators:[],attachments:1,notes:0,annotations:0},
 canSelect:false,canSearch:false,hasMore:false,canReviewMetadata:false,nativeReader:{owner,viewRevision:3,itemId:row.id,itemRevision:row.revision,choices:[{handle,title:'Paper.pdf',kind:'pdf'}],truncated:false}}};
function fixture(changeCaps:Record<string,unknown>={}){
 const sent:NativeReaderOpen[]=[];
 const port:NativeReaderOwnerPort={postMessage:message=>sent.push(message),subscribe(listener){listener({version:1,type:'workbench.reader.ready'});return()=>{};}};
 TestBed.configureTestingModule({providers:[NativeReaderStore,{provide:NATIVE_READER_OWNER_PORT,useValue:port}]});
 const reader=TestBed.inject(NativeReaderStore);
 const requests:{route:string;body:unknown}[]=[];
 const transport:typeof fetch=async(input,init)=>{
  const url=String(input);expect(url).toMatch(/^\/api\/preview\//);expect(init?.credentials).toBe('omit');expect(init?.redirect).toBe('error');
  const route=url.slice('/api/preview/'.length),body=typeof init?.body==='string'?JSON.parse(init.body):undefined;requests.push({route,body});
  switch(route){
   case 'capabilities':return Response.json({...caps,...changeCaps});
   case 'library':return Response.json({items:[row],hasMore:true,nextToken:libraryNext});
   case 'library/page':return Response.json({items:[row2],hasMore:false});
   case 'library/results':return Response.json({items:[],examined:12,unverified:1,hasMore:true,nextToken:libraryNext});
   case 'library/select':return Response.json(changeCaps['libraryTree']===true?{...detail,snapshot:{...detail.snapshot,nativeReader:{...detail.snapshot.nativeReader,defaultHandle}}}:detail);
   case 'research':return Response.json({projects:[project],hasMore:true,nextToken:projectNext});
   case 'research/page':return Response.json({projects:[{...project,id:id(23),name:'Next project'}],hasMore:false});
   case 'research/select':return Response.json(wrap(base),{headers:{'X-Litshop-Task-Offer':offer}});
   case 'research/coordinator':return Response.json(coord);
   case 'research/coordinator-history':return Response.json(coordHistory,{headers:{'X-Litshop-Task-Offer':offer}});
   case 'research/evidence':return Response.json({...evidence,total:0,rows:[]});
   case 'research/task':return Response.json(wrap(taskView),{headers:{'X-Litshop-Task-Offer':offer}});
   case 'research/task-history':return Response.json(taskHistory,{headers:{'X-Litshop-Task-Offer':offer}});
   case 'clear':return Response.json({ok:true});
   default:throw Error('Forbidden route');
  }
 };
 return {host:new NativeReadHost(transport,reader),reader,requests,sent,transport};
}

describe('Actual private native read adapter, no HTTP owner expansion',()=>{
 it('uses one native capability request, exact current opaque continuation and real reader projection stripped from generic metadata',async()=>{
  const {host,reader,requests,sent,transport}=fixture();
  const cap=await host.capabilities();expect(cap.libraryPagination).toBe(true);expect(cap.researchPagination).toBe(true);
  expect(cap.libraryMetadataSearch).toBeUndefined();expect(cap.libraryPageRestore).toBeUndefined();
  expect(requests.filter(r=>r.route==='capabilities')).toHaveLength(1);
  const page=await host.library();expect(page.nextToken).toBe(libraryNext);expect(page.restoreToken).toBeUndefined();
  const message=await host.selectItem(page.items[0]!);
  expect(message).toEqual(decodeLibraryHostMessage(message));expect(message.type==='library.snapshot'&&message.snapshot).not.toHaveProperty('nativeReader');
  expect(reader.view()?.choices[0]?.kind).toBe('pdf');
  expect(requests.find(r=>r.route==='library/select')?.body).toEqual({itemId:row.id,revision:row.revision});
  await expect(new BrowserReadHost(transport).selectItem(row)).rejects.toBeDefined();
  const next=await host.library(undefined,libraryNext);expect(next.items).toEqual([row2]);expect(reader.view()).toBeNull();
  const length=requests.length;
  await expect(host.library(undefined,libraryNext)).rejects.toBeDefined();await expect(host.restoreLibrary(libraryNext)).rejects.toBeDefined();
  await expect(host.library(undefined,undefined,'private query')).rejects.toBeDefined();await expect(host.createIndependentChat(id(30))).rejects.toBeDefined();await expect(host.assetsVersion()).rejects.toBeDefined();
  expect(requests).toHaveLength(length);expect(sent).toHaveLength(0);
  const sealed=await host.sealedResults();expect(sealed).toEqual({items:[],examined:12,unverified:1,hasMore:true,nextToken:libraryNext});
 });
 it('uses exact trusted explicit row selection for default alias; auto-select and stale row do not open',async()=>{
  const {host,reader,requests,sent}=fixture({libraryTree:true});
  await host.capabilities();const page=await host.library();
  await host.selectItem(page.items[0]!);expect(sent).toHaveLength(0);
  // Synthetic DOM events are not genuine activation. The second fixture
  // stands in for the native trusted-event flag, not a physical HWND test.
  await expect(host.selectItemFromUser(page.items[0]!,new AbortController().signal,false,new Event('click'))).rejects.toBeDefined();
  const trusted={isTrusted:true} as Event;
  await expect(host.selectItemFromUser({...page.items[0]!,revision:'1'},new AbortController().signal,false,trusted)).rejects.toBeDefined();
  await host.selectItemFromUser(page.items[0]!,new AbortController().signal,false,trusted);
  expect(sent).toHaveLength(1);expect(sent[0]?.target).toBe(defaultHandle);expect(reader.opening()).toBe(true);
  const count=requests.length;
  await expect(host.selectItemFromUser(page.items[0]!,new AbortController().signal,false,trusted)).rejects.toBeDefined();
  expect(requests).toHaveLength(count);expect(sent).toHaveLength(1);
 });
 it('preserves native project pagination and inherited task, coordinator, history, evidence decoding with exact actual offer header',async()=>{
  const {host,reader,requests}=fixture();const captures:(string|undefined)[]=[];
  let blocked=false;
  const unbind=host.bindNativeTaskReadFence(()=>blocked?undefined:value=>captures.push(value));
  await host.capabilities();expect(captures).toEqual([]);
  const list=await host.projects();expect(list.nextToken).toBe(projectNext);
  const next=await host.projectsPage(projectNext);expect(next.projects[0]?.name).toBe('Next project');
  const n=requests.length;await expect(host.projectsPage(projectNext)).rejects.toBeDefined();expect(requests).toHaveLength(n);
  const fresh=await host.projects();
  const scoped=await host.selectProject(fresh.projects[0]!);
  expect(scoped.projectId).toBe(project.id);expect(captures.at(-1)).toBe(offer);
  const coordinator=await host.coordinator(project,scoped);expect(captures.at(-1)).toBeUndefined();
  expect(await host.coordinatorHistory(project,scoped,coordinator)).toEqual(coordHistory);expect(captures.at(-1)).toBe(offer);
  expect((await host.researchEvidence(project,scoped,evidence)).total).toBe(0);
  const selected=await host.selectTask(project,scoped,task);expect(selected.taskId).toBe(task);
  expect(await host.taskHistory(project,selected,attempt)).toEqual(taskHistory);
  expect(requests.find(r=>r.route==='research/task')?.body).toEqual({projectId:project.id,taskId:task,revision:8});
  expect(requests.find(r=>r.route==='research/task-history')?.body).toEqual({projectId:project.id,generation:'3',revision:9,taskId:task,attemptId:attempt});
  expect(requests.find(r=>r.route==='research/evidence')?.body).toEqual(evidence);
  const p=await host.library();await host.selectItem(p.items[0]!);expect(reader.view()).not.toBeNull();
  blocked=true;const count=requests.length;
  await expect(host.projects()).rejects.toBeDefined();expect(requests).toHaveLength(count);
  blocked=false;await host.projects();expect(reader.view()).toBeNull();
  unbind();
 });
 it('native private binding unavailable in ordinary document and rejects capabilities advertising browser-only write/restore',async()=>{
  expect(connectPrivateNativeWorkbench(window,document)).toBeUndefined();
  const {host,requests}=fixture({independentChatCreate:true});
  await expect(host.capabilities()).rejects.toBeDefined();
  await expect(host.projects()).rejects.toBeDefined();
  expect(requests).toHaveLength(1);
 });
});
