import { InjectionToken } from '@angular/core';
import { isItemRevision, type LibraryItemSummary } from '../../../../src/library-contracts.js';
import {decodeNativeCollectionTree,matchesNativeCollection,type NativeCollectionTree,type NativeCollectionSelection} from './native-collection-tree';
import type { NativeReaderOwnerPort } from '../native-reader';
import { decodeNativeReaderEdge,type NativeReaderEdge } from '../native-reader/native-reader-contract';

export const NATIVE_READER_ENTRY='https://litshop.localhost/browser.html';
export type NativeLibraryErrorCode='transport'|'http-stale'|'http-unavailable'|'projection'|'too-large'|'invalid-json';
export class NativeLibraryReadError extends Error { constructor(readonly category:NativeLibraryErrorCode){super(category);} }
export interface NativeLibraryCapability {readonly libraryPagination:boolean;readonly sealedResults:boolean;readonly libraryTree?:boolean}
export interface NativeLibraryPage {
 readonly items:LibraryItemSummary[];readonly hasMore:boolean;readonly nextToken?:string;readonly examined?:number;readonly unverified?:number;
}
export interface NativeLibraryReadPort {
 capabilities(signal:AbortSignal):Promise<NativeLibraryCapability>;
 page(root:'library'|'results',token:string|undefined,signal:AbortSignal):Promise<NativeLibraryPage>;
 select(row:LibraryItemSummary,signal:AbortSignal):Promise<unknown>;
}
export const NATIVE_LIBRARY_READS=new InjectionToken<NativeLibraryReadPort>('Dedicated private native library reads');
const object=(v:unknown):v is Record<string,unknown>=>v!==null&&typeof v==='object'&&!Array.isArray(v);
const exact=(v:Record<string,unknown>,need:string[],optional:string[]=[])=>need.every(k=>Object.hasOwn(v,k))&&Object.keys(v).every(k=>need.includes(k)||optional.includes(k));
const uuid=(v:unknown):v is string=>typeof v==='string'&&/^[0-9a-f]{8}-(?:[0-9a-f]{4}-){3}[0-9a-f]{12}$/.test(v)&&v!=='00000000-0000-0000-0000-000000000000';
const count=(v:unknown,max:number):v is number=>typeof v==='number'&&Number.isSafeInteger(v)&&v>=0&&v<=max;
const text=(v:unknown):v is string=>typeof v==='string'&&v.length<=8192&&!v.includes('\0');
function demand(ok:unknown):asserts ok{if(!ok)throw new NativeLibraryReadError('projection');}
type Route='library/tree'|'library/tree/page'|'library/collection'|'library/collection/page'|'capabilities'|'library'|'library/page'|'library/results'|'library/results/page'|'library/select';

/** Private WebView2 custom-protocol read subset, using the exact existing
 * native BrowserReadHost.nativeRead routes and DTO bounds. It is deliberately
 * not an extension of the public HTTP BrowserReadHost (whose capability and
 * ordinary library page rules differ). No arbitrary route/address/import. */
export class PrivateNativeLibraryReads implements NativeLibraryReadPort{
 private caps?:NativeLibraryCapability;
 private held?:{root:'library'|'results'|'collection';page:NativeLibraryPage;selection?:NativeCollectionSelection};
 private tree?:NativeCollectionTree;
 private treeTokens=new Set<string>();
 private collectionTokens=new Set<string>();
 private serial=0;
 constructor(private readonly fetchNative:typeof fetch){}
 private async request(route:Route,signal:AbortSignal,body?:Record<string,string>):Promise<unknown>{
  if(signal.aborted)throw new NativeLibraryReadError('http-stale');
  const combined=AbortSignal.any([signal,AbortSignal.timeout(20_000)]);
  let response:Response;
  try{response=await this.fetchNative('/api/preview/'+route,{method:body?'POST':'GET',headers:body?{'Content-Type':'application/json',Accept:'application/json','X-Litshop-Preview':'1'}:{Accept:'application/json','X-Litshop-Preview':'1'},...(body?{body:JSON.stringify(body)}:{}),credentials:'omit',cache:'no-store',redirect:'error',signal:combined});}
  catch{throw new NativeLibraryReadError('transport');}
  if(!response.ok)throw new NativeLibraryReadError(response.status===409?'http-stale':'http-unavailable');
  demand(response.headers.get('Content-Type')?.toLowerCase().startsWith('application/json')&&response.body);
  const reader=response.body.getReader(),chunks:Uint8Array[]=[];let length=0;
  try{for(;;){const {done,value}=await reader.read();if(done)break;if(!value)continue;length+=value.byteLength;if(length>1024*1024){await reader.cancel();throw new NativeLibraryReadError('too-large');}chunks.push(value);}}
  finally{reader.releaseLock();}
  if(signal.aborted)throw new NativeLibraryReadError('http-stale');
  const joined=new Uint8Array(length);let offset=0;for(const chunk of chunks){joined.set(chunk,offset);offset+=chunk.byteLength;}
  try{return JSON.parse(new TextDecoder('utf-8',{fatal:true}).decode(joined));}catch{throw new NativeLibraryReadError('invalid-json');}
 }
 async capabilities(signal:AbortSignal):Promise<NativeLibraryCapability>{
  const raw=await this.request('capabilities',signal);return this.acceptCapabilities(raw);
 }
 /** Same exact actual native capability reply observed by the shared read
  * adapter; no second native capability round trip necessary. */
 acceptCapabilities(raw:unknown):NativeLibraryCapability{
  demand(object(raw)&&raw.version===1&&raw.readOnly===true&&raw.library===true&&typeof raw.researchProgress==='boolean'&&!Object.hasOwn(raw,'independentChatCreate')&&!Object.hasOwn(raw,'libraryMetadataSearch')&&!Object.hasOwn(raw,'libraryPageRestore')&&
   (raw.libraryPagination===undefined||raw.libraryPagination===true)&&(raw.libraryTree===undefined||raw.libraryTree===true&&raw.libraryPagination===true)&&(raw.sealedResearchResultList===undefined||raw.sealedResearchResultList===true));
  if(raw.libraryTree!==true)this.retireTree();
  return this.caps={libraryPagination:raw.libraryPagination===true,sealedResults:raw.sealedResearchResultList===true,...(raw.libraryTree===true?{libraryTree:true}:{})};
 }
 async page(root:'library'|'results',token:string|undefined,signal:AbortSignal):Promise<NativeLibraryPage>{
  const caps=this.caps;demand(caps&&(root==='library'||caps.sealedResults)&&
   (token===undefined||uuid(token)&&this.held?.root===root&&this.held.page.nextToken===token&&(root==='results'||caps.libraryPagination)));
  const serial=++this.serial;this.held=undefined;this.collectionTokens.clear();
  const route=root==='results'?(token===undefined?'library/results':'library/results/page'):(token===undefined?'library':'library/page');
  const raw=await this.request(route,signal,token===undefined?undefined:{token});demand(serial===this.serial&&!signal.aborted);
  const page=this.decodePage(raw,root,token,caps.libraryPagination);
  this.held={root,page};return page;
 }
 private decodePage(raw:unknown,root:'library'|'results'|'collection',token:string|undefined,paging:boolean):NativeLibraryPage{
  demand(object(raw)&&Array.isArray(raw.items)&&typeof raw.hasMore==='boolean');
  if(root==='results'){
   demand(exact(raw,['items','hasMore','examined','unverified'],['nextToken'])&&count(raw.examined,12)&&count(raw.unverified,raw.examined)&&raw.items.length+raw.unverified<=raw.examined&&(!raw.hasMore||raw.examined===12)&&raw.hasMore===(raw.nextToken!==undefined));
  }else{
   demand(exact(raw,['items','hasMore'],['nextToken'])&&raw.items.length<=(paging?64:256)&&
    (paging?raw.hasMore===(raw.nextToken!==undefined):raw.nextToken===undefined));
  }
  demand(raw.nextToken===undefined||uuid(raw.nextToken)&&raw.nextToken!==token);
  const items:LibraryItemSummary[]=raw.items.map((row:unknown)=>{
   demand(object(row)&&exact(row,['id','title','revision'])&&uuid(row.id)&&text(row.title)&&isItemRevision(row.revision)&&(root!=='results'||BigInt(row.revision)>1n));
   return {id:row.id,title:row.title,revision:row.revision};
  });
  demand(new Set(items.map(r=>r.id)).size===items.length&&(root!=='results'||items.every((r,i)=>i===0||items[i-1]!.id<r.id)));
  const page:NativeLibraryPage={items,hasMore:raw.hasMore,...(uuid(raw.nextToken)?{nextToken:raw.nextToken}:{}),...(root==='results'?{examined:raw.examined as number,unverified:raw.unverified as number}:{})};
  return page;
 }
 retireTree():void{
  this.serial++;this.tree=undefined;this.treeTokens.clear();this.collectionTokens.clear();
  if(this.held?.root==='collection')this.held=undefined;
 }
 async treePage(token:string|undefined,signal:AbortSignal):Promise<NativeCollectionTree>{
  demand(this.caps?.libraryTree===true&&(token===undefined||uuid(token)&&this.tree?.nextToken===token&&!this.treeTokens.has(token)));
  const serial=++this.serial,prior=token!==undefined?this.tree:undefined;
  if(token){this.treeTokens.add(token);}else{this.treeTokens.clear();if(this.held?.root==='collection')this.held=undefined;}
  this.tree=undefined;
  try{
   const raw=await this.request(token===undefined?'library/tree':'library/tree/page',signal,token===undefined?undefined:{token});
   demand(serial===this.serial&&!signal.aborted);
   const tree=decodeNativeCollectionTree(raw,prior,token);
   demand(tree&&(!tree.nextToken||!this.treeTokens.has(tree.nextToken)));
   this.tree=tree;return tree;
  }catch(error){if(serial===this.serial)this.retireTree();throw error;}
 }
 async collectionPage(selection:NativeCollectionSelection,token:string|undefined,signal:AbortSignal):Promise<NativeLibraryPage>{
  demand(this.caps?.libraryTree===true&&matchesNativeCollection(this.tree,selection)&&
   (token===undefined||uuid(token)&&!this.collectionTokens.has(token)&&this.held?.root==='collection'&&this.held.page.nextToken===token&&
   this.held.selection?.collection===selection.collection&&this.held.selection.treeOwner===selection.treeOwner&&this.held.selection.organizationRevision===selection.organizationRevision));
  const serial=++this.serial;this.held=undefined;
  if(token===undefined)this.collectionTokens.clear();else this.collectionTokens.add(token);
  try{
   const raw=await this.request(token===undefined?'library/collection':'library/collection/page',signal,token===undefined?{treeOwner:selection.treeOwner,organizationRevision:selection.organizationRevision,collection:selection.collection}:{token});
   demand(serial===this.serial&&!signal.aborted);
   const page=this.decodePage(raw,'collection',token,true);
   demand(!page.hasMore||page.items.length===64);
   demand(!page.nextToken||!this.collectionTokens.has(page.nextToken));
   this.held={root:'collection',page,selection:Object.freeze({...selection})};return page;
  }catch(error){if(serial===this.serial)this.retireTree();throw error;}
 }
 async select(row:LibraryItemSummary,signal:AbortSignal):Promise<unknown>{
  demand(this.held?.page.items.some(r=>r.id===row.id&&r.revision===row.revision&&r.title===row.title));
  return this.request('library/select',signal,{itemId:row.id,revision:row.revision});
 }
}

interface WebViewReaderBridge{
 postMessage(message:unknown):void;
 addEventListener(type:'message',listener:(event:{data:unknown})=>void):void;
 removeEventListener(type:'message',listener:(event:{data:unknown})=>void):void;
}
/** Explicit native-only binding. Canonical private mapped origin/top-level
 * document required; URL check is not physical owner authority. Chrome
 * WebView2 method receiver is kept intact, no iframe/public preview fallback. */
export function connectPrivateNativeReader(win:Window,doc:Document):{reads:NativeLibraryReadPort;reader:NativeReaderOwnerPort;dispose:()=>void}|undefined{
 try{
  if(doc.URL!==NATIVE_READER_ENTRY||win.top!==win||doc.defaultView!==win)return;
  const bridge=(win as unknown as {chrome?:{webview?:WebViewReaderBridge}}).chrome?.webview;
  if(!bridge||typeof bridge.postMessage!=='function'||typeof bridge.addEventListener!=='function'||typeof bridge.removeEventListener!=='function'||typeof win.fetch!=='function')return;
  // Bind before awaiting Angular's application bootstrap. A physical
  // ready/clear can occur in that gap; keep only its last exact edge, never
  // a raw message queue, reply, metadata or permission.
  let listener:((message:unknown)=>void)|undefined,latest:NativeReaderEdge|undefined,disposed=false;
  const receive=(event:{data:unknown})=>{
   if(disposed)return;const edge=decodeNativeReaderEdge(event.data);if(!edge)return;
   if(listener)listener(edge);else if(edge.type!=='workbench.reader.result')latest=edge;
  };
  const dispose=()=>{if(disposed)return;disposed=true;listener=undefined;latest=undefined;bridge.removeEventListener('message',receive);};
  bridge.addEventListener('message',receive);
  const reader:NativeReaderOwnerPort={postMessage:message=>{if(disposed)throw Error('Reader owner retired');bridge.postMessage(message);},
   subscribe(next){if(disposed||listener)throw Error('Reader owner already mounted');listener=next;
    const edge=latest;latest=undefined;if(edge)next(edge);return dispose;
   }};
  return {reads:new PrivateNativeLibraryReads((input,init)=>win.fetch(input,init)),reader,dispose};
 }catch{return undefined;}
}
