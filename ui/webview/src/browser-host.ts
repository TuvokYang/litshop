// Real browser preview transport. Only fixed same-origin read-only daemon
// bridge endpoints; never imports fixture data or accesses local files/URLs.
import {decodeLibraryHostMessage,isItemRevision,type LibraryHostMessage,type LibraryItemSummary} from './library-contracts.js';
import {decodeHostMessage,type HostMessage,type ResearchSnapshot} from './contracts.js';
import {boardSequence,decodeBoardEventBatch,type BoardEventBatch} from './research-board-events.js';
export interface BrowserCapabilities {version:1;readOnly:true;library:true;researchProgress:boolean;researchProgressEvents?:true}
export interface LibraryPage {items:LibraryItemSummary[];hasMore:boolean}
export interface ResearchProject {id:string;name:string;generation:string}
export interface ProjectPage {projects:ResearchProject[];hasMore:boolean}
export interface AssetsVersion {version:1;cssRevision:string;jsRevision:string}
export type PreviewSelection={mode:'library';itemId?:string}|{mode:'research';projectId?:string;taskId?:string};
type Route='capabilities'|'library'|'library/select'|'research'|'research/select'|'research/task'|'research/events'|'clear'|'assets-version';
const record=(x:unknown):x is Record<string,unknown>=>!!x&&typeof x==='object'&&!Array.isArray(x);
const text=(x:unknown):x is string=>typeof x==='string'&&x.length<=8192&&!x.includes('\0');
const uuid=(x:unknown):x is string=>typeof x==='string'&&/^[0-9a-f]{8}-(?:[0-9a-f]{4}-){3}[0-9a-f]{12}$/.test(x)&&x!=='00000000-0000-0000-0000-000000000000';
const hash=(x:unknown):x is string=>typeof x==='string'&&/^[0-9a-f]{64}$/.test(x);
// Only exact opaque identities may survive a hot reload. Never serialize a
// snapshot, transcript, metadata, file path, credentials, generation or hash.
export function parsePreviewSelection(raw:unknown):PreviewSelection|undefined{
 if(!record(raw))return undefined;
 if(raw.mode==='library'&&Object.keys(raw).every(k=>k==='mode'||k==='itemId')&&(raw.itemId===undefined||uuid(raw.itemId)))return raw.itemId?{mode:'library',itemId:raw.itemId}:{mode:'library'};
 if(raw.mode==='research'&&Object.keys(raw).every(k=>k==='mode'||k==='projectId'||k==='taskId')&&(raw.projectId===undefined||uuid(raw.projectId))&&(raw.taskId===undefined||(uuid(raw.projectId)&&uuid(raw.taskId))))return {mode:'research',...(raw.projectId?{projectId:raw.projectId}:{}),...(raw.taskId?{taskId:raw.taskId}:{})};
 return undefined;
}
const cssAssets=['gallery.css','research.css','library.css','browser.css','projected-conveyor.css'];
// Only the four already-loaded static style assets at the same exact base
// origin may be refreshed, with the server's exact revision hash query.
export function refreshedStylesheet(href:string,base:string,revision:string):string|undefined{
 if(!hash(revision))return undefined;
 try{const url=new URL(href,base),root=new URL(base);if(url.origin!==root.origin||url.username||url.password||url.hash||(url.search&&!/^\?v=[0-9a-f]{64}$/.test(url.search))||!cssAssets.some(name=>url.pathname===new URL(name,base).pathname))return undefined;
  url.search='';url.searchParams.set('v',revision);return url.href;
 }catch{return undefined}
}
const positiveInt=(x:unknown):x is number=>typeof x==='number'&&Number.isSafeInteger(x)&&x>0;
type PreviewErrorCode='transport'|'http-stale'|'http-unavailable'|'projection'|'too-large'|'invalid-json';
class PreviewError extends Error {constructor(readonly code:PreviewErrorCode){super(code)}}
export function previewErrorCategory(error:unknown):PreviewErrorCode|'unexpected'{return error instanceof PreviewError?error.code:'unexpected'}
function demand(ok:unknown):asserts ok {if(!ok)throw new PreviewError('projection')}
export class BrowserReadHost {
 // Window.fetch requires the Window receiver in Chromium. Never capture it
 // as an unbound instance method (Illegal invocation before any HTTP request).
 constructor(private readonly transport:typeof fetch=(input,init)=>globalThis.fetch(input,init)){}
 private async request(route:Route,body?:Record<string,string|number>,signal?:AbortSignal):Promise<unknown>{
  const timeout=AbortSignal.timeout(20_000);const combined=signal?AbortSignal.any([signal,timeout]):timeout;
  let response:Response;try{response=await this.transport('/api/preview/'+route,{method:body?'POST':'GET',headers:body?{'Content-Type':'application/json',Accept:'application/json','X-Litshop-Preview':'1'}:{Accept:'application/json','X-Litshop-Preview':'1'},...(body?{body:JSON.stringify(body)}:{}),signal:combined,credentials:'omit',cache:'no-store',redirect:'error'})}catch{throw new PreviewError('transport')}
  if(!response.ok)throw new PreviewError(response.status===409?'http-stale':'http-unavailable');
  demand(response.headers.get('Content-Type')?.toLowerCase().startsWith('application/json'));
  // Streaming bound even where a Content-Length is absent or untrusted.
  demand(response.body);const reader=response.body.getReader();const chunks:Uint8Array[]=[];let count=0;
  try{for(;;){const {done,value}=await reader.read();if(done)break;if(!value)continue;count+=value.byteLength;if(count>1024*1024){await reader.cancel();throw new PreviewError('too-large')}chunks.push(value)}}finally{reader.releaseLock()}
  const bytes=new Uint8Array(count);let offset=0;for(const chunk of chunks){bytes.set(chunk,offset);offset+=chunk.length}try{return JSON.parse(new TextDecoder('utf-8',{fatal:true}).decode(bytes))}catch{throw new PreviewError('invalid-json')}
 }
 async capabilities(signal?:AbortSignal):Promise<BrowserCapabilities>{
  const value=await this.request('capabilities',undefined,signal);demand(record(value)&&value.version===1&&value.readOnly===true&&value.library===true&&typeof value.researchProgress==='boolean');demand(value.researchProgressEvents===undefined||value.researchProgressEvents===true&&value.researchProgress===true);return {version:1,readOnly:true,library:true,researchProgress:value.researchProgress,...(value.researchProgressEvents===true?{researchProgressEvents:true as const}:{})};
 }
 async library(signal?:AbortSignal):Promise<LibraryPage>{
  const raw=await this.request('library',undefined,signal);demand(record(raw)&&Array.isArray(raw.items)&&raw.items.length<=256&&typeof raw.hasMore==='boolean');
  const items:LibraryItemSummary[]=raw.items.map(value=>{demand(record(value)&&uuid(value.id)&&text(value.title)&&isItemRevision(value.revision));return {id:value.id,title:value.title,revision:value.revision}});
  demand(new Set(items.map(x=>x.id)).size===items.length);return {items,hasMore:raw.hasMore};
 }
 async selectItem(item:LibraryItemSummary,signal?:AbortSignal):Promise<LibraryHostMessage>{
  demand(uuid(item.id)&&isItemRevision(item.revision));
  const decoded=decodeLibraryHostMessage(await this.request('library/select',{itemId:item.id,revision:item.revision},signal));
  demand(decoded?.type==='library.snapshot'&&decoded.snapshot.detail?.summary.id===item.id&&decoded.snapshot.detail.summary.revision===item.revision&&decoded.snapshot.detail.summary.title===item.title&&!decoded.snapshot.canReviewMetadata&&!decoded.snapshot.detail.editable&&!decoded.snapshot.detail.manifestSha256);
  return decoded;
 }
 async projects(signal?:AbortSignal):Promise<ProjectPage>{
  const raw=await this.request('research',undefined,signal);demand(record(raw)&&Array.isArray(raw.projects)&&raw.projects.length<=256&&typeof raw.hasMore==='boolean');
  const projects:ResearchProject[]=raw.projects.map(value=>{demand(record(value)&&uuid(value.id)&&text(value.name)&&isItemRevision(value.generation));return {id:value.id,name:value.name,generation:value.generation}});
  demand(new Set(projects.map(x=>x.id)).size===projects.length);return {projects,hasMore:raw.hasMore};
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
 async boardEvents(project:ResearchProject,snapshot:ResearchSnapshot,afterSequence:string,signal?:AbortSignal):Promise<BoardEventBatch>{
  demand(snapshot.projectId===project.id&&snapshot.taskId===project.id&&snapshot.progress?.selection==='project'&&positiveInt(snapshot.revision)&&boardSequence(afterSequence));
  const batch=decodeBoardEventBatch(await this.request('research/events',{projectId:project.id,revision:snapshot.revision,afterSequence},signal));
  demand(batch&&batch.projectId===project.id&&batch.generation===project.generation&&batch.revision===snapshot.revision&&batch.afterSequence===afterSequence);return batch;
 }
 async assetsVersion(signal?:AbortSignal):Promise<AssetsVersion>{
  const raw=await this.request('assets-version',undefined,signal);demand(record(raw)&&raw.version===1&&hash(raw.cssRevision)&&hash(raw.jsRevision));return {version:1,cssRevision:raw.cssRevision,jsRevision:raw.jsRevision};
 }
 async clear(view:'library'|'research',signal?:AbortSignal):Promise<void>{
  const raw=await this.request('clear',{view},signal);demand(record(raw)&&raw.ok===true);
 }
}
