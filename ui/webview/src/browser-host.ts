// Real browser preview transport. Only fixed same-origin read-only daemon
// bridge endpoints; never imports fixture data or accesses local files/URLs.
import {decodeEvidenceQuery,decodeEvidencePage,type EvidenceQuery,type EvidencePage} from './research-evidence-presentation.js';
import {decodeLibraryHostMessage,isItemRevision,type LibraryHostMessage,type LibraryItemSummary} from './library-contracts.js';
import {decodeHostMessage,type HostMessage,type ResearchSnapshot} from './contracts.js';
import {decodeCoordinatorHistory,decodeTaskHistory,type CoordinatorHistorySnapshot,type TaskHistorySnapshot} from './coordinator-history-presentation.js';
import {decodeCoordinatorSnapshot,type CoordinatorSnapshot} from './coordinator-presentation.js';
import {boardSequence,decodeBoardEventBatch,type BoardEventBatch} from './board-event-journal.js';
import {decodeHandoffHistory,decodeHandoffDetail,sameHandoffQuery,matchHandoffDetail,type HandoffHistory,type HandoffQuery,type HandoffDetailQuery} from './handoff-presentation.js';
import {decodeTaskCardDetail,decodeTaskCardDetailQuery,type TaskCardDetail,type TaskCardDetailQuery} from './task-card-details.js';
import {decodeNativeAgentSettingsReadOnlySnapshot,type SettingsSnapshot} from './agent-settings-contract.js';
export interface BrowserCapabilities {version:1;readOnly:true;library:true;researchProgress:boolean;libraryMetadataSearch?:true;libraryPageRestore?:true;libraryPagination?:true;libraryTree?:true;researchPagination?:true;sealedResearchResultList?:true;independentChatRead?:true;independentChatCreate?:true;researchProgressEvents?:true;researchTaskDetails?:true;researchCoordinatorProgress?:true;researchCoordinatorHistory?:true;researchTaskHistory?:true;researchHandoffHistory?:true;researchBoardSignals?:true;researchEvidence?:true;researchProgressCoordinatorEvents?:true;agentSettingsRead?:true}
export interface LibraryPage {items:LibraryItemSummary[];hasMore:boolean;nextToken?:string;query?:string;restoreToken?:string}
export interface SealedResultLibraryPage extends LibraryPage {examined:number;unverified:number;nextToken?:string}
export interface ResearchProject {id:string;name:string;generation:string}
export interface ProjectPage {projects:ResearchProject[];hasMore:boolean;nextToken?:string}
/** Reissue an exact previously viewed ordinal after real native scope
 * retirement. Old opaque cursors never survive this operation. If the
 * catalog has shortened, the last current page is returned (not an
 * inferred replacement selection). Explicit paging remains unbounded;
 * automatic restoration is bounded to protect the foreground read lane. */
export async function reissueIndexPage<T extends {nextToken?:string}>(depth:number,first:()=>Promise<T>,next:(token:string)=>Promise<T>,current:()=>boolean):Promise<{page:T;depth:number}>{
 demand(Number.isSafeInteger(depth)&&depth>=0&&depth<=128&&current());
 let page=await first(),at=0;demand(current());
 while(at<depth&&page.nextToken){page=await next(page.nextToken);at++;demand(current())}
 return {page,depth:at};
}
export interface IndependentChatSummary {id:string;title:string;revision:string;messageCount:number;workspaceReady:boolean}
export interface IndependentChatPage {chats:IndependentChatSummary[];hasMore:boolean;nextBefore?:string}
export interface IndependentChatCursor {messageIndex:number;byteOffset:number}
export interface IndependentChatChunk extends IndependentChatCursor {human:boolean;text:string;messageComplete:boolean}
export interface IndependentChatHistory {summary:IndependentChatSummary;chunks:IndependentChatChunk[];next?:IndependentChatCursor}
export interface AssetsVersion {version:1;cssRevision:string;jsRevision:string}
export type PreviewSelection={mode:'library';itemId?:string;sealedResults?:true;restoreToken?:string}|{mode:'research';projectId?:string;taskId?:string;coordinatorId?:string;chatId?:string};
type Route='capabilities'|'library'|'library/search'|'library/page'|'library/restore'|'library/results'|'library/results/page'|'library/select'|'research'|'research/page'|'research/select'|'research/task'|'research/task-details'|'research/evidence'|'research/events'|'research/coordinator'|'research/coordinator-history'|'research/task-history'|'research/handoffs'|'research/handoff-detail'|'chats'|'chats/page'|'chats/read'|'chats/create'|'clear'|'assets-version'|'agent/settings';
const record=(x:unknown):x is Record<string,unknown>=>!!x&&typeof x==='object'&&!Array.isArray(x);
const text=(x:unknown):x is string=>typeof x==='string'&&x.length<=8192&&!x.includes('\0');
const uuid=(x:unknown):x is string=>typeof x==='string'&&/^[0-9a-f]{8}-(?:[0-9a-f]{4}-){3}[0-9a-f]{12}$/.test(x)&&x!=='00000000-0000-0000-0000-000000000000';
const hash=(x:unknown):x is string=>typeof x==='string'&&/^[0-9a-f]{64}$/.test(x);
// Only exact opaque identities may survive a hot reload. Never serialize a
// snapshot, transcript, metadata, file path, credentials, generation or hash.
export function parsePreviewSelection(raw:unknown):PreviewSelection|undefined{
 if(!record(raw))return undefined;
 if(raw.mode==='library'&&Object.keys(raw).every(k=>k==='mode'||k==='itemId'||k==='sealedResults'||k==='restoreToken')&&(raw.restoreToken===undefined||uuid(raw.restoreToken)&&raw.sealedResults===undefined)&&(raw.itemId===undefined||uuid(raw.itemId))&&(raw.sealedResults===undefined||raw.sealedResults===true))return {mode:'library',...(raw.itemId?{itemId:raw.itemId}:{}),...(raw.sealedResults?{sealedResults:true}:{}),...(uuid(raw.restoreToken)?{restoreToken:raw.restoreToken}:{})};
 if(raw.mode==='research'&&Object.keys(raw).every(k=>k==='mode'||k==='chatId')&&uuid(raw.chatId))return {mode:'research',chatId:raw.chatId};
 if(raw.mode==='research'&&Object.keys(raw).every(k=>k==='mode'||k==='projectId'||k==='taskId'||k==='coordinatorId')&&(raw.projectId===undefined||uuid(raw.projectId))&&(raw.taskId===undefined||(uuid(raw.projectId)&&uuid(raw.taskId)))&&(raw.coordinatorId===undefined||(raw.taskId===undefined&&uuid(raw.projectId)&&uuid(raw.coordinatorId)&&raw.coordinatorId!==raw.projectId)))return {mode:'research',...(raw.projectId?{projectId:raw.projectId}:{}),...(raw.taskId?{taskId:raw.taskId}:{}),...(raw.coordinatorId?{coordinatorId:raw.coordinatorId}:{})};
 return undefined;
}
const cssAssets=['gallery.css','research.css','library.css','browser.css','projected-conveyor.css','agent-settings.css','rich-content.css','api-statistics.css'];
// Only the four already-loaded static style assets at the same exact base
// origin may be refreshed, with the server's exact revision hash query.
export function refreshedStylesheet(href:string,base:string,revision:string):string|undefined{
 if(!hash(revision))return undefined;
 try{const url=new URL(href,base),root=new URL(base);if(url.origin!==root.origin||url.username||url.password||url.hash||(url.search&&!/^\?v=[0-9a-f]{64}$/.test(url.search))||!cssAssets.some(name=>url.pathname===new URL(name,base).pathname))return undefined;
  url.search='';url.searchParams.set('v',revision);return url.href;
 }catch{return undefined}
}
const positiveInt=(x:unknown):x is number=>typeof x==='number'&&Number.isSafeInteger(x)&&x>0;
type PreviewErrorCode='library-reload-reset'|'transport'|'http-stale'|'http-unavailable'|'projection'|'too-large'|'invalid-json';
class PreviewError extends Error {constructor(readonly code:PreviewErrorCode){super(code)}}
export function previewErrorCategory(error:unknown):PreviewErrorCode|'unexpected'{return error instanceof PreviewError?error.code:'unexpected'}
function demand(ok:unknown):asserts ok {if(!ok)throw new PreviewError('projection')}
const exactKeys=(v:Record<string,unknown>,required:string[],optional:string[]=[])=>required.every(k=>Object.hasOwn(v,k))&&Object.keys(v).every(k=>required.includes(k)||optional.includes(k));
const u32=(v:unknown,max:number):v is number=>typeof v==='number'&&Number.isSafeInteger(v)&&v>=0&&v<=max;
const bytes=(s:string)=>new TextEncoder().encode(s).length;
function standaloneSummary(v:unknown):IndependentChatSummary{
 demand(record(v)&&exactKeys(v,['id','title','revision','messageCount','workspaceReady'])&&uuid(v.id)&&typeof v.title==='string'&&bytes(v.title)<=4096&&!/[\u0000-\u001f\u007f]/.test(v.title)&&isItemRevision(v.revision)&&u32(v.messageCount,8192)&&typeof v.workspaceReady==='boolean');
 return {id:v.id,title:v.title,revision:v.revision,messageCount:v.messageCount,workspaceReady:v.workspaceReady};
}
function standaloneCursor(v:unknown):IndependentChatCursor{
 demand(record(v)&&exactKeys(v,['messageIndex','byteOffset'])&&u32(v.messageIndex,8192)&&u32(v.byteOffset,2*1024*1024));return {messageIndex:v.messageIndex,byteOffset:v.byteOffset};
}
export function decodeIndependentPage(raw:unknown,before?:string):IndependentChatPage{
 demand(record(raw)&&exactKeys(raw,['chats','hasMore'],['nextBefore'])&&Array.isArray(raw.chats)&&raw.chats.length<=32&&typeof raw.hasMore==='boolean'&&(raw.nextBefore===undefined||raw.hasMore&&isItemRevision(raw.nextBefore)&&(!before||BigInt(raw.nextBefore)<BigInt(before))));
 const chats=raw.chats.map(standaloneSummary);demand(new Set(chats.map(r=>r.id)).size===chats.length);return {chats,hasMore:raw.hasMore,...(raw.nextBefore?{nextBefore:raw.nextBefore}:{})};
}
export function decodeIndependentHistory(raw:unknown,row:IndependentChatSummary,cursor:IndependentChatCursor):IndependentChatHistory{
 demand(record(raw)&&exactKeys(raw,['summary','chunks'],['next'])&&Array.isArray(raw.chunks)&&raw.chunks.length<=32);
 const summary=standaloneSummary(raw.summary);demand(summary.id===row.id&&summary.revision===row.revision&&summary.title===row.title&&summary.messageCount===row.messageCount);
 let index=cursor.messageIndex,offset=cursor.byteOffset,total=0;
 const chunks:IndependentChatChunk[]=raw.chunks.map((v:unknown)=>{
   demand(record(v)&&exactKeys(v,['messageIndex','byteOffset','human','text','messageComplete'])&&v.messageIndex===index&&v.byteOffset===offset&&index<summary.messageCount&&typeof v.human==='boolean'&&typeof v.text==='string'&&typeof v.messageComplete==='boolean');
   const size=bytes(v.text);demand(size<=32*1024&&Boolean(size||v.messageComplete));total+=size;demand(total<=224*1024);
   const part={messageIndex:index,byteOffset:offset,human:v.human,text:v.text,messageComplete:v.messageComplete};
   if(v.messageComplete){index++;offset=0;}else offset+=size;
   return part;
 });
 const next=raw.next===undefined?undefined:standaloneCursor(raw.next);
 demand(next?chunks.length>0&&next.messageIndex===index&&next.byteOffset===offset&&index<summary.messageCount:index===summary.messageCount&&offset===0);
 return {summary,chunks,...(next?{next}:{})};
}
export type BrowserReadHostMode='browser-preview'|'native-read';
export const NATIVE_WORKBENCH_ENTRY='https://litshop.localhost/browser.html';
/** Private custom-protocol document mode is restrictive presentation only.
 * Authenticity and native scope are enforced by the OS host, not this URL.
 * Other paths/schemes at the private mapped origin must not auto-bootstrap.
 */
export function workbenchHostMode(documentUrl:string):BrowserReadHostMode|undefined{
 if(documentUrl===NATIVE_WORKBENCH_ENTRY)return 'native-read';
 try{
  const url=new URL(documentUrl);
  if(url.hostname==='litshop.localhost'||url.protocol==='litshop:')return;
 }catch{return;}
 return 'browser-preview';
}
export class BrowserReadHost {
 private capabilitiesValue?:BrowserCapabilities;
 private readonly indexPage={library:{epoch:0,token:undefined as string|undefined},research:{epoch:0,token:undefined as string|undefined}};
 private nativeTaskReadFence?:()=>((offerId:string|undefined)=>void)|undefined;
 private settingsCapabilityProbe?:object;
 private settingsReadPermit?:object;
 // Window.fetch requires the Window receiver in Chromium. Never capture it
 // as an unbound instance method (Illegal invocation before any HTTP request).
 constructor(private readonly transport:typeof fetch=(input,init)=>globalThis.fetch(input,init),readonly hostMode:BrowserReadHostMode='browser-preview'){}
 /** Default fetch reaches the actual WebView2 private custom protocol.
  * A controlled port may be injected for independent transport tests only.
  * Either uses the same strict read mode, routes and DTO decoder. */
 static nativeRead(transport?:typeof fetch){return new BrowserReadHost(transport,'native-read')}
 /** Native-only local presentation/read overlap fence. No new read route or
  * authority. Every noncapability request crosses it before actual fetch. */
 bindNativeTaskReadFence(fence:()=>((offerId:string|undefined)=>void)|undefined):()=>void{
  if(this.hostMode!=='native-read'||this.nativeTaskReadFence)throw new PreviewError('projection');
  this.nativeTaskReadFence=fence;return ()=>{if(this.nativeTaskReadFence===fence)this.nativeTaskReadFence=undefined}
 }
 private async request(route:Route,body?:Record<string,string|number>,signal?:AbortSignal):Promise<unknown>{
  if(this.hostMode==='native-read'&&(route==='chats/create'||route==='assets-version'||route==='library/search'||route==='library/restore'))throw new PreviewError('projection');
  if(route==='agent/settings'&&(!this.canReadAgentSettings()||body!==undefined||signal?.aborted))throw new PreviewError('projection');
  if(route==='research/page'&&this.hostMode!=='native-read')throw new PreviewError('projection');
  if(signal?.aborted)throw new PreviewError('http-stale');
  const taskFence=this.hostMode==='native-read'&&route!=='capabilities'?this.nativeTaskReadFence:undefined;
  const taskRead=taskFence?.();if(taskFence&&!taskRead)throw new PreviewError('http-stale');
  const timeout=AbortSignal.timeout(20_000);const combined=signal?AbortSignal.any([signal,timeout]):timeout;
  let response:Response;try{response=await this.transport('/api/preview/'+route,{method:body?'POST':'GET',headers:body?{'Content-Type':'application/json',Accept:'application/json','X-Litshop-Preview':'1'}:{Accept:'application/json','X-Litshop-Preview':'1'},...(body?{body:JSON.stringify(body)}:{}),signal:combined,credentials:'omit',cache:'no-store',redirect:'error'})}catch{throw new PreviewError(combined.aborted?'http-stale':'transport')}
  if(combined.aborted)throw new PreviewError('http-stale');
  if(!response.ok)throw new PreviewError(response.status===409?'http-stale':'http-unavailable');
  demand(response.headers.get('Content-Type')?.toLowerCase().startsWith('application/json'));
  // Streaming bound even where a Content-Length is absent or untrusted.
  demand(response.body);const reader=response.body.getReader();const chunks:Uint8Array[]=[];let count=0;
  try{for(;;){
   const {done,value}=await reader.read();if(done)break;
   if(combined.aborted){void reader.cancel().catch(()=>{});throw new PreviewError('http-stale')}
   if(!value)continue;count+=value.byteLength;if(count>1024*1024){void reader.cancel().catch(()=>{});throw new PreviewError('too-large')}chunks.push(value);
  }}catch(error){if(error instanceof PreviewError)throw error;throw new PreviewError(combined.aborted?'http-stale':'transport')}finally{reader.releaseLock()}
  // A custom native fetch may deliver completed bytes despite an aborted
  // selection. Never publish that late projection/offer, including timeout.
  if(combined.aborted)throw new PreviewError('http-stale');
  const bytes=new Uint8Array(count);let offset=0;for(const chunk of chunks){bytes.set(chunk,offset);offset+=chunk.length}let raw:unknown;try{raw=JSON.parse(new TextDecoder('utf-8',{fatal:true}).decode(bytes))}catch{throw new PreviewError('invalid-json')}
  // Actual private native successful read response only. No browser-preview
  // header or raw response body can establish this local offer correlation.
  if(taskRead)taskRead(response.headers.get('X-Litshop-Task-Offer')??undefined);return raw
 }
 async capabilities(signal?:AbortSignal):Promise<BrowserCapabilities>{
  // A new actual capability query retires the old settings read permit,
  // including errors/abort and out-of-order capability responses.
  const settingsProbe={};this.settingsCapabilityProbe=settingsProbe;this.settingsReadPermit=undefined;
  const value=await this.request('capabilities',undefined,signal);demand(record(value)&&value.version===1&&value.readOnly===true&&value.library===true&&typeof value.researchProgress==='boolean'&&(this.hostMode!=='native-read'||!Object.hasOwn(value,'independentChatCreate')));demand(value.libraryMetadataSearch===undefined||this.hostMode==='browser-preview'&&value.libraryMetadataSearch===true);demand(value.libraryPageRestore===undefined||this.hostMode==='browser-preview'&&value.libraryPageRestore===true);demand(value.libraryPagination===undefined||this.hostMode==='native-read'&&value.libraryPagination===true);demand(value.libraryTree===undefined||this.hostMode==='native-read'&&value.libraryTree===true&&value.libraryPagination===true);demand(value.researchPagination===undefined||this.hostMode==='native-read'&&value.researchPagination===true);demand(value.sealedResearchResultList===undefined||value.sealedResearchResultList===true);demand(value.researchProgressEvents===undefined||value.researchProgressEvents===true&&value.researchProgress===true);demand(value.researchCoordinatorProgress===undefined||value.researchCoordinatorProgress===true&&value.researchProgress===true);demand(value.researchTaskDetails===undefined||value.researchTaskDetails===true&&value.researchProgress===true);demand(value.researchCoordinatorHistory===undefined||value.researchCoordinatorHistory===true&&value.researchCoordinatorProgress===true);demand(value.researchProgressCoordinatorEvents===undefined||value.researchProgressCoordinatorEvents===true&&value.researchCoordinatorProgress===true&&value.researchProgressEvents===true);demand(value.researchHandoffHistory===undefined||value.researchHandoffHistory===true&&value.researchProgress===true);demand(value.researchEvidence===undefined||value.researchEvidence===true&&value.researchProgress===true);demand(value.researchBoardSignals===undefined||value.researchBoardSignals===true&&value.researchHandoffHistory===true&&value.researchProgressEvents===true);demand(value.researchTaskHistory===undefined||value.researchTaskHistory===true&&value.researchProgress===true);demand(value.independentChatRead===undefined||value.independentChatRead===true);demand(value.independentChatCreate===undefined||value.independentChatCreate===true&&value.independentChatRead===true);
  demand(value.agentSettingsRead===undefined||value.agentSettingsRead===true&&this.hostMode==='native-read');
  const settingsRead=value.agentSettingsRead===true&&this.settingsCapabilityProbe===settingsProbe&&!signal?.aborted;
  if(settingsRead)this.settingsReadPermit=settingsProbe;
  return this.capabilitiesValue={version:1,readOnly:true,library:true,researchProgress:value.researchProgress,...(settingsRead?{agentSettingsRead:true as const}:{}),...(value.libraryMetadataSearch===true?{libraryMetadataSearch:true as const}:{}),...(value.libraryPageRestore===true?{libraryPageRestore:true as const}:{}),...(value.libraryPagination===true?{libraryPagination:true as const}:{}),...(value.libraryTree===true?{libraryTree:true as const}:{}),...(value.researchPagination===true?{researchPagination:true as const}:{}),...(value.sealedResearchResultList===true?{sealedResearchResultList:true as const}:{}),...(value.independentChatRead===true?{independentChatRead:true as const}:{}),...(value.independentChatCreate===true?{independentChatCreate:true as const}:{}),...(value.researchProgressEvents===true?{researchProgressEvents:true as const}:{}),...(value.researchTaskDetails===true?{researchTaskDetails:true as const}:{}),...(value.researchCoordinatorProgress===true?{researchCoordinatorProgress:true as const}:{}),...(value.researchCoordinatorHistory===true?{researchCoordinatorHistory:true as const}:{}),...(value.researchTaskHistory===true?{researchTaskHistory:true as const}:{}),...(value.researchHandoffHistory===true?{researchHandoffHistory:true as const}:{}),...(value.researchBoardSignals===true?{researchBoardSignals:true as const}:{}),...(value.researchEvidence===true?{researchEvidence:true as const}:{}),...(value.researchProgressCoordinatorEvents===true?{researchProgressCoordinatorEvents:true as const}:{})};
 }
 /** Only a current actual native capability can offer this closed read.
  * Presentation cannot choose a path, arbitrary route, write or launch. */
 canReadAgentSettings():boolean{return this.hostMode==='native-read'&&this.settingsReadPermit!==undefined}
 /** Actual native owner retirement invalidates in-flight settings reads;
  * the caller must obtain a fresh physical capability before any reopen. */
 retireAgentSettingsRead(){this.settingsCapabilityProbe=undefined;this.settingsReadPermit=undefined}
 async agentSettings(signal?:AbortSignal):Promise<SettingsSnapshot>{
  const permit=this.settingsReadPermit;
  demand(this.canReadAgentSettings()&&permit&&!signal?.aborted);
  const raw=await this.request('agent/settings',undefined,signal);
  demand(this.settingsReadPermit===permit&&!signal?.aborted);
  const decoded=decodeNativeAgentSettingsReadOnlySnapshot(raw);
  demand(decoded&&uuid(decoded.viewId)&&decoded.viewId[14]==='4'&&/[89ab]/.test(decoded.viewId[19]!));
  return decoded;
 }
 /** A native index token belongs to the exact current issued page and is
  * consumed before requesting its replacement. No generic cursor, offset,
  * old-page replay, or ordinary HTTP preview mutation. */
 private beginIndexPage(kind:'library'|'research',token?:string):number{
  const state=this.indexPage[kind],enabled=kind==='library'?this.capabilitiesValue?.libraryPagination:this.capabilitiesValue?.researchPagination;
  demand(token===undefined||this.hostMode==='native-read'&&enabled===true&&uuid(token)&&token===state.token);
  demand(state.epoch<Number.MAX_SAFE_INTEGER);state.token=undefined;return ++state.epoch;
 }
 private finishIndexPage(kind:'library'|'research',epoch:number,raw:Record<string,unknown>,token?:string):string|undefined{
  const state=this.indexPage[kind],enabled=kind==='library'?this.capabilitiesValue?.libraryPagination:this.capabilitiesValue?.researchPagination;
  demand(state.epoch===epoch);
  if(this.hostMode==='native-read'&&enabled===true){
   demand(exactKeys(raw,[kind==='library'?'items':'projects','hasMore'],['nextToken'])&&raw.hasMore===(raw.nextToken!==undefined)&&(raw.nextToken===undefined||uuid(raw.nextToken)&&raw.nextToken!==token));
   return state.token=raw.nextToken as string|undefined;
  }
  demand(raw.nextToken===undefined&&token===undefined);return undefined;
 }
 async libraryPage(token:string,signal?:AbortSignal):Promise<LibraryPage>{demand(this.hostMode==='native-read');return this.readLibraryPage(token,signal)}
 private async readLibraryPage(token:string|undefined,signal?:AbortSignal):Promise<LibraryPage>{
  const epoch=this.beginIndexPage('library',token),native=this.hostMode==='native-read'&&this.capabilitiesValue?.libraryPagination===true;
  const raw=await this.request(token===undefined?'library':'library/page',token===undefined?undefined:{token},signal);
  demand(record(raw)&&Array.isArray(raw.items)&&raw.items.length<=(native?64:256)&&typeof raw.hasMore==='boolean');
  const items:LibraryItemSummary[]=raw.items.map(value=>{demand(record(value)&&uuid(value.id)&&text(value.title)&&isItemRevision(value.revision)&&(!native||exactKeys(value,['id','title','revision'])));return {id:value.id,title:value.title,revision:value.revision}});
  demand(new Set(items.map(x=>x.id)).size===items.length);
  const nextToken=this.finishIndexPage('library',epoch,raw,token);return {items,hasMore:raw.hasMore,...(nextToken?{nextToken}:{})};
 }
 async library(signal?:AbortSignal,token?:string,query?:string):Promise<LibraryPage>{
  if(this.hostMode==='native-read'){demand(query===undefined);return this.readLibraryPage(token,signal)}
  demand(token===undefined||uuid(token));
  demand(query===undefined||this.capabilitiesValue?.libraryMetadataSearch===true&&typeof query==='string'&&query.trim()===query&&query.length>0&&!query.includes('\0')&&new TextEncoder().encode(query).length<=4096);
  const raw=await this.request(token!==undefined?'library/page':query!==undefined?'library/search':'library',token!==undefined?{token}:query!==undefined?{query}:undefined,signal);
  return this.decodeLibraryPage(raw,token,query,false);
 }
 async restoreLibrary(token:string,signal?:AbortSignal):Promise<LibraryPage>{
  demand(this.hostMode==='browser-preview'&&this.capabilitiesValue?.libraryPageRestore===true&&uuid(token));
  return this.decodeLibraryPage(await this.request('library/restore',{token},signal),token,undefined,true);
 }
 private decodeLibraryPage(raw:unknown,token:string|undefined,query:string|undefined,restoring:boolean):LibraryPage{
  demand(record(raw));
  if(restoring){demand(raw.query===undefined||this.capabilitiesValue?.libraryMetadataSearch===true&&typeof raw.query==='string'&&raw.query.trim()===raw.query&&raw.query.length>0&&!raw.query.includes('\0')&&bytes(raw.query)<=4096);query=raw.query as string|undefined;}
  demand(exactKeys(raw,['items','hasMore'],['nextToken','query','restoreToken'])&&raw.query===query&&Array.isArray(raw.items)&&raw.items.length<=64&&typeof raw.hasMore==='boolean'&&raw.hasMore===(raw.nextToken!==undefined)&&(!raw.hasMore||raw.items.length===64)&&(raw.nextToken===undefined||uuid(raw.nextToken)&&raw.nextToken!==token)&&(this.capabilitiesValue?.libraryPageRestore===true?uuid(raw.restoreToken)&&raw.restoreToken!==token&&raw.restoreToken!==raw.nextToken:raw.restoreToken===undefined));
  const items:LibraryItemSummary[]=raw.items.map(value=>{demand(record(value)&&uuid(value.id)&&text(value.title)&&isItemRevision(value.revision));return {id:value.id,title:value.title,revision:value.revision}});
  demand(new Set(items.map(x=>x.id)).size===items.length);return {items,hasMore:raw.hasMore,...(raw.nextToken?{nextToken:raw.nextToken}:{}),...(query!==undefined?{query}:{}),...(uuid(raw.restoreToken)?{restoreToken:raw.restoreToken}:{})};
 }
 async sealedResults(token?:string,signal?:AbortSignal):Promise<SealedResultLibraryPage>{
  demand(this.capabilitiesValue?.sealedResearchResultList===true&&(token===undefined||uuid(token)));
  this.beginIndexPage('library');
  const raw=await this.request(token===undefined?'library/results':'library/results/page',token===undefined?undefined:{token},signal);
  demand(record(raw)&&exactKeys(raw,['items','examined','unverified','hasMore'],['nextToken'])&&Array.isArray(raw.items)&&u32(raw.examined,12)&&u32(raw.unverified,raw.examined)&&raw.items.length+raw.unverified<=raw.examined&&typeof raw.hasMore==='boolean'&&raw.hasMore===(raw.nextToken!==undefined)&&(!raw.hasMore||raw.examined===12)&&(raw.nextToken===undefined||uuid(raw.nextToken)&&raw.nextToken!==token));
  const items:LibraryItemSummary[]=raw.items.map(v=>{demand(record(v)&&exactKeys(v,['id','title','revision'])&&uuid(v.id)&&text(v.title)&&isItemRevision(v.revision)&&BigInt(v.revision)>1n);return {id:v.id,title:v.title,revision:v.revision}});
  demand(items.every((r,i)=>!i||items[i-1]!.id<r.id));
  return {items,examined:raw.examined,unverified:raw.unverified,hasMore:raw.hasMore,...(raw.nextToken?{nextToken:raw.nextToken}:{})};
 }
 async selectItem(item:LibraryItemSummary,signal?:AbortSignal,requireSealed=false):Promise<LibraryHostMessage>{
  demand(uuid(item.id)&&isItemRevision(item.revision));
  const decoded=decodeLibraryHostMessage(await this.request('library/select',{itemId:item.id,revision:item.revision},signal),this.hostMode==='native-read');
  demand(decoded?.type==='library.snapshot'&&decoded.snapshot.detail?.summary.id===item.id&&decoded.snapshot.detail.summary.revision===item.revision&&decoded.snapshot.detail.summary.title===item.title&&!decoded.snapshot.canReviewMetadata&&!decoded.snapshot.detail.editable&&!decoded.snapshot.detail.manifestSha256&&(!requireSealed||!!decoded.snapshot.detail.researchResult)&&(decoded.snapshot.nativeReader===undefined||this.hostMode==='native-read'&&decoded.snapshot.mode==='detail'));
  return decoded;
 }
 async independentChats(before?:string,signal?:AbortSignal):Promise<IndependentChatPage>{
  demand(this.capabilitiesValue?.independentChatRead===true&&(before===undefined||isItemRevision(before)));
  return decodeIndependentPage(await this.request(before?'chats/page':'chats',before?{before}:undefined,signal),before);
 }
 async independentHistory(row:IndependentChatSummary,cursor:IndependentChatCursor={messageIndex:0,byteOffset:0},signal?:AbortSignal):Promise<IndependentChatHistory>{
  demand(this.capabilitiesValue?.independentChatRead===true);standaloneSummary(row);standaloneCursor(cursor);
  return decodeIndependentHistory(await this.request('chats/read',{chatId:row.id,revision:row.revision,...cursor},signal),row,cursor);
 }
 async createIndependentChat(id:string,signal?:AbortSignal):Promise<IndependentChatSummary>{
  demand(this.capabilitiesValue?.independentChatCreate===true&&uuid(id)&&id[14]==='4'&&/[89ab]/.test(id[19]!));
  const row=standaloneSummary(await this.request('chats/create',{chatId:id},signal));demand(row.id===id&&row.workspaceReady&&row.messageCount===0);return row;
 }
 async projects(signal?:AbortSignal):Promise<ProjectPage>{return this.readProjectPage(undefined,signal)}
 async projectsPage(token:string,signal?:AbortSignal):Promise<ProjectPage>{return this.readProjectPage(token,signal)}
 private async readProjectPage(token:string|undefined,signal?:AbortSignal):Promise<ProjectPage>{
  const epoch=this.beginIndexPage('research',token),native=this.hostMode==='native-read'&&this.capabilitiesValue?.researchPagination===true;
  const raw=await this.request(token===undefined?'research':'research/page',token===undefined?undefined:{token},signal);
  demand(record(raw)&&Array.isArray(raw.projects)&&raw.projects.length<=(native?64:256)&&typeof raw.hasMore==='boolean');
  const projects:ResearchProject[]=raw.projects.map(value=>{demand(record(value)&&uuid(value.id)&&text(value.name)&&isItemRevision(value.generation)&&(!native||exactKeys(value,['id','name','generation'])));return {id:value.id,name:value.name,generation:value.generation}});
  demand(new Set(projects.map(x=>x.id)).size===projects.length);
  const nextToken=this.finishIndexPage('research',epoch,raw,token);return {projects,hasMore:raw.hasMore,...(nextToken?{nextToken}:{})};
 }
 private researchMessage(raw:unknown,projectId:string,taskId:string,selection:'project'|'task'):ResearchSnapshot{
  const decoded=decodeHostMessage(raw);demand(decoded?.type==='research.snapshot');
  const s=decoded.snapshot;demand(s.projectId===projectId&&s.taskId===taskId&&s.progress?.selection===selection&&s.progress.transcriptAvailable===false&&!s.canSend&&!s.canStop&&!s.canAttach&&!s.artifactCapabilities);
  // This bridge exposes actual read projections only; no artifact opening,
  // provider configuration, transcript body or undeclared write affordance.
  demand(!s.artifacts?.some(a=>a.actions.length>0));return s;
 }
 async selectProject(project:ResearchProject,signal?:AbortSignal):Promise<ResearchSnapshot>{
  demand(uuid(project.id)&&isItemRevision(project.generation));
  return this.researchMessage(await this.request('research/select',{projectId:project.id,generation:project.generation},signal),project.id,project.id,'project');
 }
 async selectTask(project:ResearchProject,snapshot:ResearchSnapshot,taskId:string,signal?:AbortSignal):Promise<ResearchSnapshot>{
  demand(snapshot.projectId===project.id&&snapshot.taskId===project.id&&snapshot.progress?.selection==='project'&&snapshot.progress.canSelectTask===true&&snapshot.progress.tasks?.some(t=>t.id===taskId)&&uuid(taskId)&&positiveInt(snapshot.revision));
  return this.researchMessage(await this.request('research/task',{projectId:project.id,taskId,revision:snapshot.revision},signal),project.id,taskId,'task');
 }
 async handoffHistory(q:HandoffQuery,signal?:AbortSignal):Promise<HandoffHistory>{
  demand(this.capabilitiesValue?.researchHandoffHistory===true);
  const raw=await this.request('research/handoffs',{projectId:q.projectId,generation:q.generation,revision:q.viewRevision,participantId:q.participant.id,participantKind:q.participant.kind},signal);
  const h=decodeHandoffHistory(raw);demand(h&&sameHandoffQuery(h,q));return h;
 }
 async handoffDetail(history:HandoffHistory,query:HandoffDetailQuery,signal?:AbortSignal){
  demand(this.capabilitiesValue?.researchHandoffHistory===true);const q=matchHandoffDetail(history,query),row=q&&history.rows.find(r=>r.eventId===q.eventId);demand(q&&row);
  const raw=await this.request('research/handoff-detail',{projectId:q.projectId,generation:q.generation,revision:q.viewRevision,participantId:q.participant.id,participantKind:q.participant.kind,eventId:q.eventId},signal);
  const d=decodeHandoffDetail(raw,q,row);demand(d);return d;
 }
 async taskHistory(project:ResearchProject,snapshot:ResearchSnapshot,attemptId:string,signal?:AbortSignal):Promise<TaskHistorySnapshot>{
  demand(this.capabilitiesValue?.researchTaskHistory===true&&snapshot.projectId===project.id&&snapshot.progress?.selection==='task'&&snapshot.progress.projectGeneration===project.generation&&uuid(snapshot.taskId)&&snapshot.taskId!==project.id&&positiveInt(snapshot.revision)&&uuid(attemptId)&&snapshot.progress.lastAttemptId===attemptId&&snapshot.progress.attempts?.some(a=>a.id===attemptId));
  const result=decodeTaskHistory(await this.request('research/task-history',{projectId:project.id,generation:project.generation,revision:snapshot.revision,taskId:snapshot.taskId,attemptId},signal));demand(result&&result.projectId===project.id&&result.generation===project.generation&&result.viewRevision===snapshot.revision&&result.taskId===snapshot.taskId&&result.attemptId===attemptId);return result;
 }
 async coordinator(project:ResearchProject,snapshot:ResearchSnapshot,signal?:AbortSignal):Promise<CoordinatorSnapshot>{
  demand(snapshot.projectId===project.id&&snapshot.taskId===project.id&&snapshot.progress?.selection==='project'&&positiveInt(snapshot.revision));
  const value=decodeCoordinatorSnapshot(await this.request('research/coordinator',{projectId:project.id,generation:project.generation,revision:snapshot.revision},signal));
  demand(value&&value.projectId===project.id&&value.generation===project.generation&&value.viewRevision===snapshot.revision);return value;
 }
 async coordinatorHistory(project:ResearchProject,snapshot:ResearchSnapshot,coordinator:CoordinatorSnapshot,signal?:AbortSignal):Promise<CoordinatorHistorySnapshot>{
  const main=coordinator.main;demand(main&&this.capabilitiesValue?.researchCoordinatorHistory===true&&snapshot.projectId===project.id&&snapshot.taskId===project.id&&snapshot.progress?.selection==='project'&&snapshot.revision===coordinator.viewRevision&&coordinator.projectId===project.id&&coordinator.generation===project.generation);
  const value=decodeCoordinatorHistory(await this.request('research/coordinator-history',{projectId:project.id,generation:project.generation,revision:snapshot.revision,conversationId:main.conversationId,mainRevision:main.revision},signal));
  demand(value&&value.projectId===project.id&&value.generation===project.generation&&value.viewRevision===snapshot.revision&&value.conversationId===main.conversationId&&value.mainRevision===main.revision);return value;
 }
 async taskCardDetails(project:ResearchProject,snapshot:ResearchSnapshot,query:TaskCardDetailQuery,signal?:AbortSignal):Promise<TaskCardDetail>{
  const q=decodeTaskCardDetailQuery(query);demand(q&&q.projectId===project.id&&q.generation===project.generation&&snapshot.projectId===project.id&&snapshot.taskId===project.id&&snapshot.progress?.selection==='project'&&snapshot.revision===q.revision&&snapshot.progress.projectGeneration===q.generation&&snapshot.progress.tasks?.some(t=>t.id===q.taskId&&(q.taskRevision===undefined||q.taskRevision===t.taskRevision)));
  const raw=await this.request('research/task-details',{projectId:q.projectId,generation:q.generation,revision:q.revision,taskId:q.taskId,...(q.taskRevision?{taskRevision:q.taskRevision}:{})},signal),decoded=decodeTaskCardDetail(raw,q);demand(decoded);return decoded;
 }
 async researchEvidence(project:ResearchProject,snapshot:ResearchSnapshot,query:EvidenceQuery,signal?:AbortSignal):Promise<EvidencePage>{
  const q=decodeEvidenceQuery(query);demand(this.capabilitiesValue?.researchEvidence===true&&q&&snapshot.progress?.selection==='project'&&snapshot.projectId===project.id&&q.projectId===project.id&&q.generation===project.generation&&q.viewRevision===snapshot.revision);
  const page=decodeEvidencePage(await this.request('research/evidence',{...q},signal),q);demand(page);return page;
 }
 async boardEvents(project:ResearchProject,snapshot:ResearchSnapshot,afterSequence:string,signal?:AbortSignal):Promise<BoardEventBatch>{
  demand(snapshot.projectId===project.id&&snapshot.taskId===project.id&&snapshot.progress?.selection==='project'&&positiveInt(snapshot.revision)&&boardSequence(afterSequence));
  const batch=decodeBoardEventBatch(await this.request('research/events',{projectId:project.id,generation:project.generation,revision:snapshot.revision,afterSequence},signal));
  demand(batch&&batch.projectId===project.id&&batch.generation===project.generation&&batch.revision===snapshot.revision&&batch.afterSequence===afterSequence&&(!this.capabilitiesValue||Boolean(batch.includesCoordinator)===Boolean(this.capabilitiesValue.researchProgressCoordinatorEvents)&&(batch.signals!==undefined)===Boolean(this.capabilitiesValue.researchBoardSignals)));return batch;
 }
 async assetsVersion(signal?:AbortSignal):Promise<AssetsVersion>{
  const raw=await this.request('assets-version',undefined,signal);demand(record(raw)&&raw.version===1&&hash(raw.cssRevision)&&hash(raw.jsRevision));return {version:1,cssRevision:raw.cssRevision,jsRevision:raw.jsRevision};
 }
 async clear(view:'library'|'research',signal?:AbortSignal):Promise<void>{
  this.beginIndexPage(view);
  const raw=await this.request('clear',{view},signal);demand(record(raw)&&raw.ok===true);
 }
}
