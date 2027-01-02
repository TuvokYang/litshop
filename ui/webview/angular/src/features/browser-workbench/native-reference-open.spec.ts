import {TestBed} from '@angular/core/testing';
import {describe,expect,it,vi} from 'vitest';
import type {LibraryIntent} from '../../../../src/library-contracts.js';
import {BROWSER_READ_HOST,ReadOnlyLibraryPort} from '../../core/read-only-library-port';
import {BrowserWorkbenchStore,BROWSER_SELECTION_STORAGE} from './browser-workbench-store';
import {NativeReadHost} from '../native-workbench/native-read-host';
import {NativeReaderStore,NATIVE_READER_OWNER_PORT,type NativeReaderOpen,type NativeReaderOwnerPort} from '../native-reader';

const id=(n:number)=>'321e1794-9eeb-4f19-b41a-'+String(n).padStart(12,'0');
const article={id:id(1),title:'Paper',revision:'5'},category=id(2),categoryOwner=id(3),readerOwner=id(4),defaultHandle=id(5),note=id(6);
function mount(){
 let listener:((raw:unknown)=>void)|undefined,rev=0,stale=false;
 const sent:NativeReaderOpen[]=[],requests:{route:string;body:unknown}[]=[];
 const bridge:NativeReaderOwnerPort={postMessage:m=>sent.push(m),subscribe(fn){listener=fn;fn({version:1,type:'workbench.reader.ready'});return()=>{};}};
 const transport:typeof fetch=async(input,init)=>{
  const route=String(input).replace('/api/preview/',''),body=typeof init?.body==='string'?JSON.parse(init.body):undefined;
  requests.push({route,body});
  if(route==='capabilities')return Response.json({version:1,readOnly:true,library:true,libraryPagination:true,libraryTree:true,researchProgress:false});
  if(route==='library')return Response.json({items:[article],hasMore:false});
  if(route==='library/tree')return Response.json({treeOwner:categoryOwner,organizationRevision:'7',total:1,unclassified:0,
   collections:[{id:category,name:'Research papers'}],hasMore:false});
  if(route==='library/collection'){
   expect(body).toEqual({treeOwner:categoryOwner,organizationRevision:'7',collection:category});
   return Response.json({items:[article],hasMore:false});
  }
  if(route==='library/select'){
   expect(body).toEqual({itemId:article.id,revision:article.revision});
   if(stale)return Response.json({},{status:409});
   return Response.json({version:1,type:'library.snapshot',snapshot:{mode:'detail',viewRevision:++rev,locale:'zh-CN',items:[],selectedItemId:article.id,
    canSelect:false,canSearch:false,hasMore:false,canReviewMetadata:false,detail:{summary:article,creators:[],attachments:0,notes:1,annotations:0},
    nativeReader:{owner:readerOwner,itemId:article.id,itemRevision:article.revision,viewRevision:rev,defaultHandle,
     choices:[{handle:note,title:'An exact note',kind:'rich_note'}],truncated:false}}});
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
