import {TestBed} from '@angular/core/testing';
import {describe,expect,it} from 'vitest';
import {BrowserReadHost} from '../../../../../src/browser-host.js';
import type {LibraryHostMessage} from '../../../../../src/library-contracts.js';
import {BROWSER_READ_HOST,ReadOnlyLibraryPort} from '../../../core/read-only-library-port';
import {NATIVE_READER_OWNER_PORT,NativeReaderStore,type NativeReaderOwnerPort} from '../../native-reader';
import {NativeReadHost} from '../../native-workbench/native-read-host';
import {decodeNativeCollectionTree,nativeCollectionSelection,type NativeCollectionTree} from '../../native-reader-owner/native-collection-tree';
import type {SidebarProjection} from './sidebar-store';
import {WorkbenchSidebarComponent} from './workbench-sidebar.component';

const id=(n:number)=>'321e1794-9eeb-4f19-b41a-'+String(n).padStart(12,'0');
const owner=id(1),category=id(2),child=id(3),treeToken=id(4),pageToken=id(5),second=id(6);
const row={id:id(7),title:'Shared citation',revision:'1'},other={id:id(8),title:'Next citation',revision:'2'};
const firstPage=[row,...Array.from({length:63},(_,i)=>({id:id(4000+i),title:'Reference '+i,revision:'1'}))];
const caps={version:1 as const,readOnly:true as const,library:true as const,researchProgress:false,libraryPagination:true as const,libraryTree:true as const};
const head={treeOwner:owner,organizationRevision:'0',total:3001,unclassified:2951};
const nodes=[{id:category,name:'Algorithms'},{id:child,name:'Nested',parentId:category},{id:second,name:'Another reference'}];
const partialNodes=[...nodes,...Array.from({length:125},(_,i)=>({id:id(1000+i),name:'Category '+i}))];
const complete={...head,collections:nodes,hasMore:false};
const partial={...head,collections:partialNodes,hasMore:true,nextToken:treeToken};
const continuation={...head,collections:[{id:id(3000),name:'Later nested',parentId:category}],hasMore:false};
const signal=()=>new AbortController().signal;
const eventually=async(f:()=>boolean)=>{for(let i=0;i<60;i++){if(f())return;await new Promise(resolve=>setTimeout(resolve,0));}throw Error('Not settled');};

function setup(){
 const port:NativeReaderOwnerPort={postMessage:()=>{},subscribe(fn){fn({version:1,type:'workbench.reader.ready'});return()=>{};}};
 TestBed.configureTestingModule({providers:[NativeReaderStore,ReadOnlyLibraryPort,{provide:NATIVE_READER_OWNER_PORT,useValue:port},
 {provide:BROWSER_READ_HOST,useFactory:()=>host}]});
 const reader=TestBed.inject(NativeReaderStore);
 const calls:{route:string;body:unknown}[]=[];
 let collection='',revision=0,fail=false;
 const transport:typeof fetch=async(input,init)=>{
  const route=String(input).replace('/api/preview/',''),body=typeof init?.body==='string'?JSON.parse(init.body):undefined;
  expect(init?.redirect).toBe('error');expect(init?.credentials).toBe('omit');calls.push({route,body});
  switch(route){
   case 'capabilities':return Response.json(caps);
   case 'library':return Response.json({items:[row],hasMore:false});
   case 'library/tree':return Response.json(partial);
   case 'library/tree/page':expect(body).toEqual({token:treeToken});return Response.json(continuation);
   case 'library/collection':{
    expect(body).toMatchObject({treeOwner:owner,organizationRevision:'0'});
    collection=body.collection;
    if(fail)return Response.json({},{status:409});
    return Response.json(collection==='unclassified'?{items:[other],hasMore:false}:{items:firstPage,hasMore:true,nextToken:pageToken});
   }
   case 'library/collection/page':expect(body).toEqual({token:pageToken});expect(collection).not.toBe('unclassified');return Response.json({items:[other],hasMore:false});
   case 'library/select':{
    const chosen=body.itemId===row.id?row:other;
    return Response.json({version:1,type:'library.snapshot',snapshot:{viewRevision:++revision,locale:'en-US',mode:'detail',items:[],selectedItemId:chosen.id,detail:{summary:chosen,creators:[],attachments:1,notes:0,annotations:0},
     canSelect:false,canSearch:false,hasMore:false,canReviewMetadata:false,nativeReader:{owner:id(10),viewRevision:revision,itemId:chosen.id,itemRevision:chosen.revision,choices:[{handle:id(11),title:'Paper.pdf',kind:'pdf'}],truncated:false}}});
   }
   default:throw Error('No fixture route: '+route);
  }
 };
 const host=new NativeReadHost(transport,reader);
 return {host,reader,calls,fail:()=>{fail=true;},transport};
}

describe('Private collection tree and bounded selection',()=>{
 it('strictly decodes actual counts, parent-before-child pages and same organization witness',()=>{
  const initial=decodeNativeCollectionTree(partial)!;
  expect(initial.collections).toHaveLength(128);expect(initial.total).toBe(3001);expect(initial.unclassified).toBe(2951);
  const more=decodeNativeCollectionTree(continuation,initial,treeToken)!;
  expect(more.collections).toHaveLength(129);
  expect(decodeNativeCollectionTree({...continuation,organizationRevision:'1'},initial,treeToken)).toBeUndefined();
  expect(decodeNativeCollectionTree({...complete,collections:[{id:child,name:'Orphan',parentId:category}]})).toBeUndefined();
  expect(decodeNativeCollectionTree({...continuation,collections:[nodes[0]]},initial,treeToken)).toBeUndefined();
  expect(decodeNativeCollectionTree({...complete,unclassified:3002})).toBeUndefined();
  expect(decodeNativeCollectionTree({...complete,collections:[{...nodes[0],extra:'arbitrary path'}]})).toBeUndefined();
  expect(nativeCollectionSelection(more,id(9000))).toBeUndefined();
 });
 it('actual native adapter accepts only issued categories and current private continuation, repeated citation memberships are valid',async()=>{
  const {host,reader,calls,transport}=setup();
  await host.capabilities();await host.library();
  const tree=await host.readLibraryTree(undefined,signal()),selection=nativeCollectionSelection(tree,category)!;
  const before=calls.length;
  await expect(host.readLibraryCollection({...selection,collection:id(9000)},undefined,signal())).rejects.toBeDefined();
  expect(calls).toHaveLength(before);
  const first=await host.readLibraryCollection(selection,undefined,signal());
  expect(first.items).toEqual(firstPage);await host.selectItem(row);expect(reader.view()?.choices[0]?.kind).toBe('pdf');
  const n=calls.length;await expect(host.library(undefined,pageToken)).rejects.toBeDefined();expect(calls).toHaveLength(n);
  const next=await host.readLibraryCollection(selection,pageToken,signal());expect(next.items).toEqual([other]);
  await host.selectItem(other);await expect(host.readLibraryCollection(selection,pageToken,signal())).rejects.toBeDefined();
  const secondSelection=nativeCollectionSelection(tree,second)!;
  const samePaper=await host.readLibraryCollection(secondSelection,undefined,signal());expect(samePaper.items).toEqual(firstPage);
  await host.selectItem(row);
  const continued=await host.readLibraryTree(treeToken,signal());expect(continued.collections.length).toBe(129);
  await expect(host.readLibraryTree(treeToken,signal())).rejects.toBeDefined();
  await expect(new BrowserReadHost(transport).capabilities()).rejects.toBeDefined();
 });
 it('library owner opens All then tree then selected detail, routes collection paging and renews reader after explicit More classification',async()=>{
  const {calls,reader}=setup(),port=TestBed.inject(ReadOnlyLibraryPort);let message:LibraryHostMessage|undefined;
  port.subscribe(raw=>message=raw as LibraryHostMessage);
  await port.openAll();expect(calls.map(c=>c.route)).toEqual(['capabilities','library','library/tree','library/select']);
  expect(reader.view()?.choices[0]?.kind).toBe('pdf');
  const tree=port.collectionTree()!,selection=nativeCollectionSelection(tree,category)!;
  expect(port.openCollection(selection)).toBe(true);await eventually(()=>port.status()==='ready');
  expect(port.selectedCollection()).toEqual(selection);
  expect(message?.type==='library.snapshot'&&message.snapshot.items).toEqual(firstPage);
  if(message?.type!=='library.snapshot')throw Error('No snapshot');
  port.send({version:1,type:'library.intent',requestId:'page-test',expectedViewRevision:message.snapshot.viewRevision,command:{kind:'load_more'}});
  await eventually(()=>port.status()==='ready');
  expect(calls.slice(-2).map(c=>c.route)).toEqual(['library/collection/page','library/select']);
  expect(port.moreCollections(tree,treeToken)).toBe(true);await eventually(()=>port.status()==='ready');
  expect(calls.slice(-2).map(c=>c.route)).toEqual(['library/tree/page','library/select']);
  expect(port.selectedCollection()).toEqual(selection);expect(reader.view()?.choices[0]?.kind).toBe('pdf');
  expect(port.moreCollections(tree,treeToken)).toBe(false);
 });
 it('stale classification retires list and actual tree, never manufactures an empty library count',async()=>{
  const {fail}=setup(),port=TestBed.inject(ReadOnlyLibraryPort);let last:unknown;port.subscribe(v=>last=v);
  await port.openAll();const tree=port.collectionTree()!;
  fail();expect(port.openCollection(nativeCollectionSelection(tree,category)!)).toBe(true);
  await eventually(()=>port.status()==='error');expect(port.collectionTree()).toBeNull();expect(port.selectedCollection()).toBeNull();expect(last).toEqual({version:1,type:'library.clear'});
  expect(port.openCollection(nativeCollectionSelection(tree,category)!)).toBe(false);
 });
 it('Angular sidebar uses actual counts and whole-row tree controls, selects nested classification separately from disclosure',async()=>{
  const tree=decodeNativeCollectionTree(complete)!;
  const projection:SidebarProjection={epoch:1,mode:'library',locale:'en-US',capabilities:caps,collectionTree:tree};
  const fix=TestBed.createComponent(WorkbenchSidebarComponent),sent:unknown[]=[];
  fix.componentRef.setInput('projection',projection);fix.componentInstance.intent.subscribe(v=>sent.push(v));await fix.whenStable();
  const root=fix.nativeElement as HTMLElement;
  expect(root.querySelector('.browser-library-root .browser-count')?.textContent).toBe('3001');
  expect(root.querySelector('button[aria-label="Unclassified"]')?.textContent).toContain('2951');
  expect(root.querySelector('button[aria-label="Nested"]')).toBeNull();
  const toggle=root.querySelector<HTMLButtonElement>('button[aria-label="Expand Algorithms"]')!;toggle.click();await fix.whenStable();
  expect(sent).toEqual([]);expect(root.querySelector('button[aria-label="Nested"]')).not.toBeNull();
  const nested=root.querySelector<HTMLButtonElement>('button[aria-label="Nested"]')!;
  nested.click();expect(sent.at(-1)).toMatchObject({kind:'select-collection',epoch:1,selection:{treeOwner:owner,organizationRevision:'0',collection:child}});
  expect(root.querySelector('.browser-collection-row img[src*="folder"]')).toBeNull();
  fix.componentRef.setInput('projection',{...projection,epoch:2,capabilities:{...caps,libraryTree:undefined},collectionTree:tree});
  await fix.whenStable();expect(root.querySelector('.browser-collection-row')).toBeNull();expect(root.querySelector('.browser-library-root .browser-count')).toBeNull();
 });
});
