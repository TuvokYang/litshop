import {TestBed} from '@angular/core/testing';
import {describe,expect,it,vi} from 'vitest';
import type {LibraryIntent} from '../../../../src/library-contracts.js';
import {BROWSER_READ_HOST,ReadOnlyLibraryPort} from '../../core/read-only-library-port';
import {BrowserWorkbenchStore,BROWSER_SELECTION_STORAGE} from './browser-workbench-store';
import {NativeReadHost} from '../native-workbench/native-read-host';
import {NativeReaderStore,NATIVE_READER_OWNER_PORT,type NativeReaderOpen,type NativeReaderOwnerPort} from '../native-reader';
import {WorkbenchSidebarComponent} from './sidebar/workbench-sidebar.component';
import {BrowserSidebarStore} from './sidebar/sidebar-store';

const id=(n:number)=>'321e1794-9eeb-4f19-b41a-'+String(n).padStart(12,'0');
const article={id:id(1),title:'Paper',revision:'5'},category=id(2),categoryOwner=id(3),readerOwner=id(4),defaultHandle=id(5),note=id(6),second={id:id(7),title:'Second paper',revision:'8'},secondDefault=id(8),secondPdf=id(9);
function mount(){
 let listener:((raw:unknown)=>void)|undefined,rev=0,stale=false;
 const sent:NativeReaderOpen[]=[],requests:{route:string;body:unknown}[]=[];
 const bridge:NativeReaderOwnerPort={postMessage:m=>sent.push(m),subscribe(fn){listener=fn;fn({version:1,type:'workbench.reader.ready'});return()=>{};}};
 const transport:typeof fetch=async(input,init)=>{
  const route=String(input).replace('/api/preview/',''),body=typeof init?.body==='string'?JSON.parse(init.body):undefined;
  requests.push({route,body});
  if(route==='capabilities')return Response.json({version:1,readOnly:true,library:true,libraryPagination:true,libraryTree:true,researchProgress:false});
  if(route==='library')return Response.json({items:[article,second],hasMore:false});
  if(route==='library/tree')return Response.json({treeOwner:categoryOwner,organizationRevision:'7',total:2,unclassified:0,
   collections:[{id:category,name:'Research papers'}],hasMore:false});
  if(route==='library/collection'){
   expect(body).toEqual({treeOwner:categoryOwner,organizationRevision:'7',collection:category});
   return Response.json({items:[article,second],hasMore:false});
  }
  if(route==='library/select'){
   const chosen=body.itemId===article.id?article:second,first=chosen===article;
   expect(body).toEqual({itemId:chosen.id,revision:chosen.revision});
   if(stale)return Response.json({},{status:409});
   return Response.json({version:1,type:'library.snapshot',snapshot:{mode:'detail',viewRevision:++rev,locale:'zh-CN',items:[],selectedItemId:chosen.id,
    canSelect:false,canSearch:false,hasMore:false,canReviewMetadata:false,detail:{summary:chosen,creators:[],attachments:first?0:1,notes:first?1:0,annotations:0},
    nativeReader:{owner:readerOwner,itemId:chosen.id,itemRevision:chosen.revision,viewRevision:rev,defaultHandle:first?defaultHandle:secondDefault,
     choices:first?[{handle:note,title:'An exact note',kind:'rich_note'}]:[{handle:secondPdf,title:'Second.pdf',kind:'pdf'}],truncated:false}}});
  }
  throw Error('Unexpected route '+route);
 };
 TestBed.configureTestingModule({providers:[NativeReaderStore,ReadOnlyLibraryPort,BrowserWorkbenchStore,
 {provide:NATIVE_READER_OWNER_PORT,useValue:bridge},
 {provide:BROWSER_READ_HOST,useFactory:(r:NativeReaderStore)=>new NativeReadHost(transport,r),deps:[NativeReaderStore]},
 {provide:BROWSER_SELECTION_STORAGE,useValue:null}]});
 return {workbench:TestBed.inject(BrowserWorkbenchStore),reader:TestBed.inject(NativeReaderStore),sent,requests,
  stale:()=>stale=true,result:(n:number)=>listener?.({version:1,type:'workbench.reader.result',requestId:n,outcome:'rejected'})};
}
function shown(s:BrowserWorkbenchStore){
 const scope=s.libraryScopes()[0]!,m=scope.message;if(m?.type!=='library.snapshot')throw Error('Missing current library');
 const intent:LibraryIntent={version:1,type:'library.intent',expectedViewRevision:m.snapshot.viewRevision,requestId:'row-click',
  command:{kind:'select_item',itemId:article.id,expectedRevision:article.revision}};
 return {intent,epoch:scope.epoch};
}
const trust={isTrusted:true} as Event; // explicit unit fixture of trusted DOM activation, not a physical browser event
describe('Native reference activation through actual Angular owner and adapter',()=>{
 it('category opens only its list; explicit paper opens exactly once, repeated pending click and synthetic events are refused',async()=>{
  const f=mount();await f.workbench.start();expect(f.sent).toHaveLength(0);
  const projection=f.workbench.sidebarProjection(),tree=projection.collectionTree!;
  expect(f.workbench.sidebarIntent({epoch:projection.epoch,kind:'select-collection',
   selection:{treeOwner:tree.treeOwner,organizationRevision:tree.organizationRevision,collection:category}})).toBe(true);
  await vi.waitFor(()=>expect(f.workbench.libraryStatus()).toBe('ready'));expect(f.sent).toHaveLength(0);
  const current=shown(f.workbench);
  expect(f.workbench.libraryReference({intent:current.intent,event:new Event('click')},current.epoch)).toBe(false);
  expect(f.workbench.libraryReference({intent:current.intent,event:trust},current.epoch)).toBe(true);
  expect(f.workbench.libraryReference({intent:current.intent,event:trust},current.epoch)).toBe(false);
  await vi.waitFor(()=>expect(f.sent).toHaveLength(1));
  expect(f.sent[0]?.target).toBe(defaultHandle);
  expect(f.workbench.busy()).toBe(true);
  expect(f.workbench.libraryReference({intent:shown(f.workbench).intent,event:trust},shown(f.workbench).epoch)).toBe(false);
  f.result(1);await vi.waitFor(()=>expect(f.workbench.busy()).toBe(false));
  expect(f.workbench.libraryReference({intent:current.intent,event:trust},current.epoch)).toBe(false);
 });
 it('left tree disclosure selects exact metadata only; children keep current alias, collapse is local and child opens directly',async()=>{
  const f=mount();await f.workbench.start();expect(f.sent).toHaveLength(0);
  const fix=TestBed.createComponent(WorkbenchSidebarComponent);
  fix.componentInstance.intent.subscribe(intent=>f.workbench.sidebarIntent(intent));
  fix.componentInstance.reference.subscribe(activation=>f.workbench.sidebarReference(activation));
  const present=async()=>{fix.componentRef.setInput('projection',f.workbench.sidebarProjection());await fix.whenStable();};
  await present();const root=fix.nativeElement as HTMLElement,sidebar=fix.debugElement.injector.get(BrowserSidebarStore);
  const first=root.querySelector<HTMLButtonElement>('button[aria-label="展开 Paper"]')!;
  const selectionCalls=()=>f.requests.filter(r=>r.route==='library/select').length;
  expect(root.querySelectorAll('.browser-reference-row')).toHaveLength(2);
  expect(root.querySelector('.browser-reference-child')).toBeNull();
  first.click();await fix.whenStable();
  expect(root.querySelector('.browser-reference-child')?.textContent).toContain('An exact note');
  expect(selectionCalls()).toBe(1);expect(f.sent).toHaveLength(0);
  const noteRow=sidebar.view()!.library.find(r=>r.kind==='reference-child')!;
  const staleActivation=sidebar.referenceActivation(noteRow,trust)!;
  expect(staleActivation.intent.kind).toBe('open-reference-child');
  // Collapse does not select, open or clear an unrelated user draft.
  root.querySelector<HTMLButtonElement>('button[aria-label="折叠 Paper"]')!.click();await fix.whenStable();
  expect(root.querySelector('.browser-reference-child')).toBeNull();expect(selectionCalls()).toBe(1);
  expect(sidebar.referenceActivation(noteRow,trust)).toBeUndefined();
  root.querySelector<HTMLButtonElement>('button[aria-label="展开 Second paper"]')!.click();
  await vi.waitFor(()=>expect(f.workbench.libraryStatus()).toBe('ready'));await present();
  expect(selectionCalls()).toBe(2);expect(f.sent).toHaveLength(0);
  expect(root.querySelector('.browser-reference-child')?.textContent).toContain('Second.pdf');
  expect(root.textContent).not.toContain('An exact note');
  expect(f.workbench.sidebarReference(staleActivation)).toBe(false);
  // A synthetic DOM click must not open a native document. The explicit
  // fixture of a genuinely trusted activation opens only its current child.
  root.querySelector<HTMLButtonElement>('button[aria-label="Second.pdf"]')!.click();
  expect(f.sent).toHaveLength(0);
  const child=sidebar.view()!.library.find(r=>r.kind==='reference-child')!;
  const activation=sidebar.referenceActivation(child,trust)!;
  expect(f.workbench.sidebarReference(activation)).toBe(true);
  expect(f.sent.map(x=>x.target)).toEqual([secondPdf]);
  expect(selectionCalls()).toBe(2);expect(f.workbench.sidebarReference(activation)).toBe(false);
 });
 it('left tree genuine reference body activation routes default without needing disclosure',async()=>{
  const f=mount();await f.workbench.start();
  const fix=TestBed.createComponent(WorkbenchSidebarComponent);
  fix.componentRef.setInput('projection',f.workbench.sidebarProjection());await fix.whenStable();
  const sidebar=fix.debugElement.injector.get(BrowserSidebarStore);
  const row=sidebar.view()!.library.find(r=>r.kind==='reference'&&r.title===article.title)!;
  expect(sidebar.referenceActivation(row,new Event('click'))).toBeUndefined();
  const activation=sidebar.referenceActivation(row,trust)!;
  expect(f.workbench.sidebarReference(activation)).toBe(true);
  await vi.waitFor(()=>expect(f.sent).toHaveLength(1));
  expect(f.sent[0]?.target).toBe(defaultHandle);
 });
 it('organization stale selection fails before default or note alias and does not retry',async()=>{
  const f=mount();await f.workbench.start();const current=shown(f.workbench);f.stale();
  expect(f.workbench.libraryReference({intent:current.intent,event:trust},current.epoch)).toBe(true);
  await vi.waitFor(()=>expect(f.workbench.libraryStatus()).toBe('error'));
  expect(f.sent).toHaveLength(0);expect(f.reader.view()).toBeNull();
  expect(f.requests.filter(r=>r.route==='library/select')).toHaveLength(2);
  expect(f.workbench.libraryReference({intent:current.intent,event:trust},current.epoch)).toBe(false);
 });
 it('lost native open receipt releases the actual workbench and shows only a short unconfirmed status',async()=>{
  const f=mount();await f.workbench.start();const current=shown(f.workbench);
  vi.useFakeTimers();
  try{
   expect(f.workbench.libraryReference({intent:current.intent,event:trust},current.epoch)).toBe(true);
   await vi.waitFor(()=>expect(f.sent).toHaveLength(1));
   expect(f.workbench.busy()).toBe(true);
   await vi.advanceTimersByTimeAsync(12000);
   expect(f.workbench.busy()).toBe(false);
   expect(f.workbench.readerNotice()).toContain('未确认');
   expect(f.reader.view()).toBeNull();
   f.result(1);expect(f.workbench.readerNotice()).toContain('未确认');
   await vi.advanceTimersByTimeAsync(8000);
   expect(f.workbench.readerNotice()).toBeNull();expect(f.sent).toHaveLength(1);
  }finally{vi.useRealTimers();}
 });

});
