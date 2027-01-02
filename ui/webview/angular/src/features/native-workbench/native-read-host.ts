import { BrowserReadHost, type BrowserCapabilities, type LibraryPage, type SealedResultLibraryPage, type ProjectPage, type ResearchProject, type IndependentChatSummary, type AssetsVersion } from '../../../../src/browser-host.js';
import { decodeLibraryHostMessage, isItemRevision, type LibraryHostMessage, type LibraryItemSummary, type LibrarySnapshot, type LibraryIntent } from '../../../../src/library-contracts.js';
import { NativeReaderStore } from '../native-reader';
import { connectPrivateNativeReader, NativeLibraryReadError, PrivateNativeLibraryReads, type NativeLibraryPage } from '../native-reader-owner/native-library-read';

import type {NativeCollectionTree,NativeCollectionSelection,NativeCollectionTreePort} from '../native-reader-owner/native-collection-tree';

export interface NativeReadCapabilities extends BrowserCapabilities{
 readonly libraryPagination?:true;readonly libraryTree?:true;readonly researchPagination?:true;readonly agentSettingsRead?:true;
}
export interface NativeProjectPage extends ProjectPage{readonly nextToken?:string}
export type NativeTaskReadFence=()=>((offerId:string|undefined)=>void)|undefined;
const getRoutes=new Set(['capabilities','library','library/results','research','chats','agent/settings','library/tree']);
const postRoutes=new Set(['library/page','library/results/page','library/select','research/page','research/select','research/task','research/task-details','research/evidence','research/events','research/coordinator','research/coordinator-history','research/task-history','research/handoffs','research/handoff-detail','chats/page','chats/read','clear','library/tree/page','library/collection','library/collection/page']);
const record=(v:unknown):v is Record<string,unknown>=>v!==null&&typeof v==='object'&&!Array.isArray(v);
const exact=(v:Record<string,unknown>,need:string[],optional:string[]=[])=>need.every(k=>Object.hasOwn(v,k))&&Object.keys(v).every(k=>need.includes(k)||optional.includes(k));
const uuid=(v:unknown):v is string=>typeof v==='string'&&/^[0-9a-f]{8}-(?:[0-9a-f]{4}-){3}[0-9a-f]{12}$/.test(v)&&v!=='00000000-0000-0000-0000-000000000000';
const offer=(v:unknown):v is string=>typeof v==='string'&&/^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/.test(v);
function demand(ok:unknown):asserts ok{if(!ok)throw new NativeLibraryReadError('projection');}
const fallbackSignal=():AbortSignal=>new AbortController().signal;
const sameItem=(a:LibraryItemSummary,b:LibraryItemSummary)=>a.id===b.id&&a.title===b.title&&a.revision===b.revision;
function nativeFlags(raw:unknown):{libraryPagination?:true;libraryTree?:true;researchPagination?:true;agentSettingsRead?:true}{
 demand(record(raw)&&raw.version===1&&raw.readOnly===true&&raw.library===true&&typeof raw.researchProgress==='boolean'&&
 !Object.hasOwn(raw,'independentChatCreate')&&!Object.hasOwn(raw,'libraryMetadataSearch')&&!Object.hasOwn(raw,'libraryPageRestore')&&
 ['libraryPagination','libraryTree','researchPagination','agentSettingsRead'].every(k=>raw[k]===undefined||raw[k]===true)&&(raw.libraryTree!==true||raw.libraryPagination===true));
 return {...(raw.libraryPagination===true?{libraryPagination:true as const}:{}),...(raw.libraryTree===true?{libraryTree:true as const}:{}),...(raw.researchPagination===true?{researchPagination:true as const}:{}),...(raw.agentSettingsRead===true?{agentSettingsRead:true as const}:{})};
}
async function boundedJson(response:Response,signal?:AbortSignal|null):Promise<{raw:unknown;bytes:Uint8Array<ArrayBuffer>}>{
 if(!response.ok)throw new NativeLibraryReadError(response.status===409?'http-stale':'http-unavailable');
 demand(response.headers.get('Content-Type')?.toLowerCase().startsWith('application/json')&&response.body);
 const reader=response.body.getReader(),chunks:Uint8Array[]=[];let length=0;
 try{for(;;){const {done,value}=await reader.read();if(done)break;if(!value)continue;length+=value.byteLength;if(length>1024*1024){await reader.cancel();throw new NativeLibraryReadError('too-large');}chunks.push(value);}}
 finally{reader.releaseLock();}
 if(signal?.aborted)throw new NativeLibraryReadError('http-stale');
 const bytes=new Uint8Array(length);let offset=0;for(const chunk of chunks){bytes.set(chunk,offset);offset+=chunk.byteLength;}
 let raw:unknown;try{raw=JSON.parse(new TextDecoder('utf-8',{fatal:true}).decode(bytes));}catch{throw new NativeLibraryReadError('invalid-json');}
 return {raw,bytes};
}

/** The exact existing private read URL lane, never a generic HTTP client.
 * The actual WebView2 host independently validates the physical owner,
 * one serial read receipt, request scope and backing library/project root.
 * Attach the existing NativeTaskTransport.beginRead fence before mount if
 * any active native task controls are installed. */
class NativeReadPipe{
 private fence?:NativeTaskReadFence;
 private capSerial=0;
 rawCapabilities?:unknown;
 constructor(private readonly nativeFetch:typeof fetch,private readonly reader:NativeReaderStore){}
 bind(fence:NativeTaskReadFence):()=>void{
  demand(!this.fence);this.fence=fence;return ()=>{if(this.fence===fence)this.fence=undefined;};
 }
 readonly fetch:typeof fetch=async(input,init)=>{
  demand(typeof input==='string'&&input.startsWith('/api/preview/')&&init&&init.credentials==='omit'&&init.cache==='no-store'&&init.redirect==='error');
  const route=input.slice('/api/preview/'.length),headers=new Headers(init.headers),method=init.method;
  demand(headers.get('X-Litshop-Preview')==='1'&&headers.get('Accept')==='application/json'&&
   (method==='GET'&&getRoutes.has(route)&&init.body===undefined||method==='POST'&&postRoutes.has(route)&&headers.get('Content-Type')==='application/json'&&typeof init.body==='string'));
  if(init.signal?.aborted)return Response.json({},{status:409});
  const capability=route==='capabilities',capId=capability?++this.capSerial:undefined;
  if(capability)this.rawCapabilities=undefined;
  // Exactly the legacy private native task overlap fence. No raw body or
  // preview header supplied by a different origin can create an offer.
  const fence=capability?undefined:this.fence;
  const taskRead=fence?.();
  if(fence&&!taskRead)return Response.json({},{status:409});
  // The select wrapper has already retired the prior reader and minted the
  // current ticket before the exact library/select read. Any other read is
  // a physical reader receipt retirement, including failed reads.
  if(!capability&&route!=='library/select')this.reader.invalidateBeforeRead();
  const response=await this.nativeFetch(input,init);
  if(!response.ok)return response;
  if(!capability&&!taskRead)return response; // inherited strict decoder owns body.
  const parsed=await boundedJson(response,init.signal);
  if(capability){
   demand(capId===this.capSerial);nativeFlags(parsed.raw);this.rawCapabilities=parsed.raw;
  }else{
   const header=response.headers.get('X-Litshop-Task-Offer');
   taskRead?.(offer(header)?header:undefined);
  }
  // Same bytes from the actual successful native response are passed to the
  // inherited typed decoder. Never synthesize project/task/history data.
  return new Response(parsed.bytes,{status:response.status,statusText:response.statusText,headers:response.headers});
 };
 async request(route:'research'|'research/page',signal:AbortSignal,body?:{token:string}):Promise<unknown>{
  const response=await this.fetch('/api/preview/'+route,{method:body?'POST':'GET',headers:body?{'Content-Type':'application/json',Accept:'application/json','X-Litshop-Preview':'1'}:{Accept:'application/json','X-Litshop-Preview':'1'},...(body?{body:JSON.stringify(body)}:{}),credentials:'omit',cache:'no-store',redirect:'error',signal:AbortSignal.any([signal,AbortSignal.timeout(20_000)])});
  return (await boundedJson(response,signal)).raw;
 }
}

/** Subtype of the existing BrowserReadHost so unchanged BrowserWorkbenchStore
 * can consume actual native reads without widening the ordinary HTTP lane.
 * Research detail, coordinator, histories, evidence, handoffs and board events
 * keep the exact inherited typed decoders. Only native index/presentation
 * variants are overridden, and write/HTTP-only routes are refused. */
export class NativeReadHost extends BrowserReadHost implements NativeCollectionTreePort{
 private readonly pipe:NativeReadPipe;
 private readonly libraryReads:PrivateNativeLibraryReads;
 private caps?:NativeReadCapabilities;
 private projectSerial=0;
 private projectPage?:NativeProjectPage;
 private heldLibraryPage?:{root:'library'|'results'|'collection';page:NativeLibraryPage};
 private librarySerial=0;
 private viewRevision=0;
 private capabilityTail:Promise<void>=Promise.resolve();
 private capabilitySerial=0;
 constructor(nativeFetch:typeof fetch,private readonly readerStore:NativeReaderStore){
  const pipe=new NativeReadPipe(nativeFetch,readerStore);super(pipe.fetch,'native-read');
  this.pipe=pipe;this.libraryReads=new PrivateNativeLibraryReads(pipe.fetch);
 }
 override bindNativeTaskReadFence(fence:NativeTaskReadFence):()=>void{return this.pipe.bind(fence);}
 nativeCapabilities():NativeReadCapabilities|undefined{return this.caps;}
 override async capabilities(signal?:AbortSignal):Promise<NativeReadCapabilities>{
  this.caps=undefined;const serial=++this.capabilitySerial;
  // Serialize capability parsing because BrowserReadHost retains the last
  // decoded capability for its inherited history/evidence gates.
  const previous=this.capabilityTail;
  let finish!:()=>void;this.capabilityTail=new Promise<void>(resolve=>finish=resolve);
  try{
   await previous;demand(serial===this.capabilitySerial&&!signal?.aborted);
   const common=await super.capabilities(signal);
   demand(serial===this.capabilitySerial&&!signal?.aborted);
   const raw=this.pipe.rawCapabilities,flags=nativeFlags(raw);
   // Reuse the exact one actual capability response rather than making a
   // second custom-protocol call or synthesizing HTTP-only permissions.
   this.libraryReads.acceptCapabilities(raw);
   return this.caps={...common,...flags,...(this.canReadAgentSettings()?{agentSettingsRead:true as const}:{agentSettingsRead:undefined})};
  }finally{finish();}
 }
 override async library(signal:AbortSignal=fallbackSignal(),token?:string,query?:string):Promise<LibraryPage>{
  demand(this.caps&&query===undefined);
  const page=await this.readLibrary('library',token,signal);
  return {items:page.items,hasMore:page.hasMore,...(page.nextToken?{nextToken:page.nextToken}:{})};
 }
 override async libraryPage(token:string,signal?:AbortSignal):Promise<LibraryPage>{return this.library(signal,token);}
 override async sealedResults(token?:string,signal:AbortSignal=fallbackSignal()):Promise<SealedResultLibraryPage>{
  demand(this.caps?.sealedResearchResultList===true);
  const page=await this.readLibrary('results',token,signal);
  demand(page.examined!==undefined&&page.unverified!==undefined);
  return {items:page.items,hasMore:page.hasMore,examined:page.examined,unverified:page.unverified,...(page.nextToken?{nextToken:page.nextToken}:{})};
 }
 private async readLibrary(root:'library'|'results',token:string|undefined,signal:AbortSignal):Promise<NativeLibraryPage>{
  demand(token===undefined||this.heldLibraryPage?.root===root&&this.heldLibraryPage.page.nextToken===token);
  const mine=++this.librarySerial;this.heldLibraryPage=undefined;this.readerStore.invalidateBeforeRead();
  const page=await this.libraryReads.page(root,token,signal);
  demand(mine===this.librarySerial&&!signal.aborted);this.heldLibraryPage={root,page};return page;
 }
 async readLibraryTree(token:string|undefined,signal:AbortSignal):Promise<NativeCollectionTree>{
  demand(this.caps?.libraryTree===true);
  const mine=++this.librarySerial;
  if(token===undefined&&this.heldLibraryPage?.root==='collection')this.heldLibraryPage=undefined;
  this.readerStore.invalidateBeforeRead();
  try{
   const tree=await this.libraryReads.treePage(token,signal);
   demand(mine===this.librarySerial&&!signal.aborted);return tree;
  }catch(error){if(mine===this.librarySerial&&this.heldLibraryPage?.root==='collection')this.heldLibraryPage=undefined;throw error;}
 }
 async readLibraryCollection(selection:NativeCollectionSelection,token:string|undefined,signal:AbortSignal):Promise<LibraryPage>{
  demand(this.caps?.libraryTree===true&&(token===undefined||this.heldLibraryPage?.root==='collection'&&this.heldLibraryPage.page.nextToken===token));
  const mine=++this.librarySerial;this.heldLibraryPage=undefined;this.readerStore.invalidateBeforeRead();
  const page=await this.libraryReads.collectionPage(selection,token,signal);
  demand(mine===this.librarySerial&&!signal.aborted);this.heldLibraryPage={root:'collection',page};
  return {items:page.items,hasMore:page.hasMore,...(page.nextToken?{nextToken:page.nextToken}:{})};
 }
 override async restoreLibrary(_token:string,_signal?:AbortSignal):Promise<LibraryPage>{throw new NativeLibraryReadError('http-unavailable');}
 override selectItem(item:LibraryItemSummary,signal:AbortSignal=fallbackSignal(),requireSealed=false):Promise<LibraryHostMessage>{
  return this.selectIssuedItem(item,signal,requireSealed);
 }
 async selectItemFromUser(item:LibraryItemSummary,signal:AbortSignal,requireSealed:boolean,event:Event):Promise<LibraryHostMessage>{
  demand(this.caps?.libraryTree===true&&event.isTrusted);return this.selectIssuedItem(item,signal,requireSealed,event);
 }
 private async selectIssuedItem(item:LibraryItemSummary,signal:AbortSignal,requireSealed:boolean,activation?:Event):Promise<LibraryHostMessage>{
  const a=this.heldLibraryPage,serial=this.librarySerial;
  demand(a&&a.page.items.some(row=>sameItem(row,item))&&requireSealed===(a.root==='results'));
  const row=a.page.items.find(row=>sameItem(row,item))!;
  // The internal select witness is derived only from the actually issued
  // page. Its local revision is not an OS/native receipt and is never put
  // on the physical native reader intent wire.
  const snapshot:LibrarySnapshot={viewRevision:++this.viewRevision,locale:'zh-CN',mode:'list_detail',items:a.page.items,
   canSelect:true,canSearch:false,canReviewMetadata:false,hasMore:!!a.page.nextToken,...(requireSealed?{resultListing:true as const}:{pageListing:true as const})};
  const intent:LibraryIntent={version:1,type:'library.intent',expectedViewRevision:snapshot.viewRevision,requestId:'native-read-'+snapshot.viewRevision,command:{kind:'select_item',itemId:row.id,expectedRevision:row.revision}};
  const ticket=this.readerStore.beginSelection(snapshot,intent,activation);demand(ticket);
  try{
   const raw=await this.libraryReads.select(row,signal);
   demand(!signal.aborted&&this.heldLibraryPage===a&&this.librarySerial===serial);
   const metadata=this.readerStore.completeSelection(ticket,raw);
   demand(metadata&&decodeLibraryHostMessage(metadata)?.type==='library.snapshot');
   return metadata;
  }catch(e){
   // Do not invalidate a newer selection that may already have started.
   this.readerStore.retireSelection(ticket);
   throw e;
  }
 }
 override projects(signal:AbortSignal=fallbackSignal()):Promise<NativeProjectPage>{return this.readProjects(undefined,signal);}
 override projectsPage(token:string,signal:AbortSignal=fallbackSignal()):Promise<NativeProjectPage>{return this.readProjects(token,signal);}
 private async readProjects(token:string|undefined,signal:AbortSignal):Promise<NativeProjectPage>{
  const caps=this.caps;demand(caps&&(token===undefined||caps.researchPagination===true&&uuid(token)&&this.projectPage?.nextToken===token));
  const epoch=++this.projectSerial;this.projectPage=undefined;
  const raw=await this.pipe.request(token===undefined?'research':'research/page',signal,token===undefined?undefined:{token});
  demand(epoch===this.projectSerial&&!signal.aborted&&record(raw)&&exact(raw,['projects','hasMore'],['nextToken'])&&Array.isArray(raw.projects)&&raw.projects.length<=(caps.researchPagination?64:256)&&typeof raw.hasMore==='boolean'&&
   (caps.researchPagination?raw.hasMore===(raw.nextToken!==undefined)&&(raw.nextToken===undefined||uuid(raw.nextToken)&&raw.nextToken!==token):raw.nextToken===undefined));
  const projects:ResearchProject[]=raw.projects.map((p:unknown)=>{
   demand(record(p)&&exact(p,['id','name','generation'])&&uuid(p.id)&&typeof p.name==='string'&&p.name.length<=8192&&!p.name.includes('\0')&&isItemRevision(p.generation));
   return {id:p.id,name:p.name,generation:p.generation};
  });
  demand(new Set(projects.map(p=>p.id)).size===projects.length);
  return this.projectPage={projects,hasMore:raw.hasMore,...(uuid(raw.nextToken)?{nextToken:raw.nextToken}:{})};
 }
 override async selectProject(project:ResearchProject,signal?:AbortSignal){
  demand(this.caps?.researchProgress===true&&this.projectPage?.projects.some(p=>p.id===project.id&&p.generation===project.generation&&p.name===project.name));
  return super.selectProject(project,signal);
 }
 override async createIndependentChat(_id:string,_signal?:AbortSignal):Promise<IndependentChatSummary>{throw new NativeLibraryReadError('http-unavailable');}
 override async assetsVersion(_signal?:AbortSignal):Promise<AssetsVersion>{throw new NativeLibraryReadError('http-unavailable');}
 override async clear(view:'library'|'research',signal?:AbortSignal):Promise<void>{
  if(view==='library'){this.librarySerial++;this.heldLibraryPage=undefined;this.libraryReads.retireTree();}else{this.projectSerial++;this.projectPage=undefined;}
  this.readerStore.invalidateBeforeRead();await super.clear(view,signal);
 }
}

/** Bind only the same real private top-level owner as the reader panel.
 * Install shared NATIVE_READER_OWNER_PORT using the returned reader, then
 * construct the BROWSER_READ_HOST provider with the same NativeReaderStore.
 * The HTTP-preview bootstrap must not import/use this binding. */
export function connectPrivateNativeWorkbench(win:Window,doc:Document){
 const registered=connectPrivateNativeReader(win,doc);if(!registered)return;
 return {reader:registered.reader,dispose:registered.dispose,createReadHost:(store:NativeReaderStore)=>new NativeReadHost((input,init)=>win.fetch(input,init),store)};
}
