import { TestBed } from '@angular/core/testing';
import { describe,expect,it,vi } from 'vitest';
import { BROWSER_READ_HOST,ReadOnlyLibraryPort } from '../../core/read-only-library-port';
import { BrowserReadHost } from '../../../../src/browser-host.js';
import type { LibraryIntent } from '../../../../src/library-contracts.js';
import { NATIVE_READER_OWNER_PORT,NativeReaderStore,type NativeReaderOwnerPort } from '../native-reader';
import { NativeReadHost } from '../native-workbench/native-read-host';
import { BrowserWorkbenchStore,BROWSER_SELECTION_STORAGE } from './browser-workbench-store';

const id=(n:number)=>'321e1794-9eeb-4f19-b41a-'+String(n).padStart(12,'0');
const rows=[{id:id(1),title:'First paper',revision:'2'},{id:id(2),title:'Second paper',revision:'3'},
 {id:id(3),title:'Third paper',revision:'4'},{id:id(4),title:'Fourth paper',revision:'5'}];
const detail=(row:typeof rows[number])=>Response.json({version:1,type:'library.snapshot',snapshot:{viewRevision:1,locale:'zh-CN',
 mode:'detail',items:[],selectedItemId:row.id,detail:{summary:row,creators:[],attachments:0,notes:0,annotations:0},
 canSelect:false,canSearch:false,hasMore:false,canReviewMetadata:false}});
function setup(native:boolean){
 let token:string|undefined,page=0,serial=0,held:typeof rows=[],delay=false,release:((r:Response)=>void)|undefined;
 const requests:{route:string;body:Record<string,string>|undefined;signal:AbortSignal|null|undefined}[]=[];
 const projectPage=()=>{
  held=page===0?rows.slice(0,2):rows.slice(page+1,page+2);
  token=native&&page<2?id(100+(++serial)):undefined;
  return Response.json({items:held,hasMore:!!token,...(token?{nextToken:token}:{})});
 };
 const transport:typeof fetch=async(input,init)=>{
  const route=String(input).slice('/api/preview/'.length),body=typeof init?.body==='string'?JSON.parse(init.body):undefined;
  requests.push({route,body,signal:init?.signal});
  if(route==='capabilities')return Response.json({version:1,readOnly:true,library:true,researchProgress:true,...(native?{libraryPagination:true}:{})});
  if(route==='library'){page=0;return projectPage();}
  if(route==='library/page'){expect(body?.token).toEqual(token);expect(token).toBeDefined();page++;return projectPage();}
  if(route==='library/select'){
   const row=held.find(r=>r.id===body?.itemId&&r.revision===body?.revision);expect(row).toBeDefined();
   if(delay){delay=false;return new Promise(resolve=>release=resolve);}
   return detail(row!);
  }
  if(route==='research')return Response.json({projects:[],hasMore:false});
  if(route==='clear')return Response.json({ok:true});
  throw Error('Unexpected route');
 };
 const port:NativeReaderOwnerPort={postMessage(){throw Error('No open permitted');},subscribe(listener){listener({version:1,type:'workbench.reader.ready'});return()=>{};}};
 TestBed.configureTestingModule({providers:[BrowserWorkbenchStore,ReadOnlyLibraryPort,NativeReaderStore,
 {provide:NATIVE_READER_OWNER_PORT,useValue:port},{provide:BROWSER_READ_HOST,useFactory:(r:NativeReaderStore)=>native?new NativeReadHost(transport,r):new BrowserReadHost(transport),deps:[NativeReaderStore]},
 {provide:BROWSER_SELECTION_STORAGE,useValue:null}]});
 const store=TestBed.inject(BrowserWorkbenchStore);
 return {store,requests,delay:()=>delay=true,release:(row:typeof rows[number])=>release?.(detail(row))};
}
function current(s:BrowserWorkbenchStore){
 const scope=s.libraryScopes()[0]!,msg=scope.message;
 if(msg?.type!=='library.snapshot')throw Error('Missing library');
 return {epoch:scope.epoch,snapshot:msg.snapshot};
}
function choose(store:BrowserWorkbenchStore,command:LibraryIntent['command']){
 const c=current(store);return store.libraryIntent({version:1,type:'library.intent',expectedViewRevision:c.snapshot.viewRevision,requestId:'user-click',command},c.epoch);
}
async function settle(store:BrowserWorkbenchStore){await vi.waitFor(()=>expect(store.libraryStatus()).toBe('ready'));}
describe('Native library paging and repeat-click interaction through real read adapter',()=>{
 it('serializes row clicks on a pending owner read, retains actual old selection until response and rejects old revision',async()=>{
  const f=setup(true);await f.store.start();const first=current(f.store);
  expect(first.snapshot.selectedItemId).toBe(rows[0]!.id);
  f.delay();const cmd={kind:'select_item',itemId:rows[1]!.id,expectedRevision:rows[1]!.revision} as const;
  expect(choose(f.store,cmd)).toBe(true);
  expect(f.store.busy()).toBe(true);
  expect(choose(f.store,cmd)).toBe(false);
  expect(choose(f.store,{kind:'load_more'})).toBe(false);
  expect(current(f.store).snapshot.selectedItemId).toBe(rows[0]!.id);
  await vi.waitFor(()=>expect(f.requests.filter(r=>r.route==='library/select')).toHaveLength(2));
  f.release(rows[1]!);await settle(f.store);
  expect(current(f.store).snapshot.selectedItemId).toBe(rows[1]!.id);
  expect(f.store.libraryIntent({version:1,type:'library.intent',expectedViewRevision:first.snapshot.viewRevision,requestId:'stale',command:cmd},first.epoch)).toBe(false);
 });
 it('reconstructs previous ordinal with only fresh opaque issued tokens, never reuses a retired selected page',async()=>{
  const f=setup(true);await f.store.start();
  expect(f.store.libraryPrevious()).toBeNull();
  expect(choose(f.store,{kind:'load_more'})).toBe(true);await settle(f.store);
  expect(current(f.store).snapshot.items).toEqual([rows[2]]);
  expect(choose(f.store,{kind:'load_more'})).toBe(true);await settle(f.store);
  expect(current(f.store).snapshot.items).toEqual([rows[3]]);
  const old=current(f.store),revision=f.store.libraryPrevious()!;
  expect(f.store.previousLibrary(revision,old.epoch)).toBe(true);
  expect(f.store.previousLibrary(revision,old.epoch)).toBe(false);
  await settle(f.store);
  expect(current(f.store).snapshot.items).toEqual([rows[2]]);
  expect(f.store.previousLibrary(revision,old.epoch)).toBe(false);
  expect(f.requests.filter(r=>r.route==='library/page').map(r=>r.body)).toEqual([{token:id(101)},{token:id(102)},{token:id(103)}]);
  const back=current(f.store);
  expect(f.store.previousLibrary(f.store.libraryPrevious()!,back.epoch)).toBe(true);await settle(f.store);
  expect(current(f.store).snapshot.items).toEqual(rows.slice(0,2));
  expect(f.store.libraryPrevious()).toBeNull();
 });
 it('ordinary HTTP preview has no private previous-ordinal control and never sends a native continuation',async()=>{
  const f=setup(false);
  await f.store.start();
  expect(f.store.libraryStatus()).toBe('ready');
  expect(current(f.store).snapshot.items).toEqual(rows.slice(0,2));
  expect(f.store.libraryPrevious()).toBeNull();
  expect(f.store.previousLibrary(1,0)).toBe(false);
  expect(f.requests.some(r=>r.route==='library/page')).toBe(false);
 });
});
