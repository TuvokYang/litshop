// Dedicated private-stdio owner connection. No ordinary browser APIs,
// fixture modes, model/profile identifiers or raw authorization data in the UI.
import {spawn,type ChildProcessWithoutNullStreams} from 'node:child_process';
import {createHash,randomUUID} from 'node:crypto';
import {realpath,lstat} from 'node:fs/promises';
import path from 'node:path';
import {create,toBinary,type MessageInitShape} from '@bufbuild/protobuf';
import {canonicalScope,FrameDecoder,encode,MAX_FRAME,RpcProblem,type Scope} from './rpc';
import {decodeIndependentHistory,decodeIndependentPage,type IndependentChatSummary as ChatRow,type IndependentChatHistory,type IndependentChatCursor} from '../../../ui/webview/src/browser-host';
import {validNativeInput,type NativeIndependentState} from '../../../ui/webview/src/native-independent-contract';
import {ApplicationRequestSchema,FrameSchema,NativeIndependentControlRequestSchema,ReviewNativeIndependentAgentActionSchema,ReviewNativeIndependentAgentAuthSchema,IndependentAgentPhase as Phase,IndependentAgentOperation as Operation,IndependentAgentOutcome as Outcome,IndependentWorkspaceState,type ApplicationResponse,type Frame,type NativeIndependentProfiles,type NativeIndependentProfileChoice,type NativeIndependentControlRequest,type NativeIndependentLaunchDetails,type ReviewNativeIndependentAgentAction,type ReviewNativeIndependentAgentAuth,type IndependentAgentStatus,type IndependentChatSummary,type NativeIndependentControlResult} from '../../../crates/litshop-rpc/proto/generated/ts/litshop/application/v1/application_pb';
export type NativeIndependentLaunch={executable:string;library:string;configRoot:string;workspaceBase?:string};
type Method=NonNullable<MessageInitShape<typeof ApplicationRequestSchema>['method']>;
type Reply=ApplicationResponse['result'];
type Intent='start'|'send'|'stop'|'close';
const demand:(ok:unknown)=>asserts ok=ok=>{if(!ok)throw new RpcProblem('Native conversation scope or receipt changed')};
const uuid=(v:unknown):v is string=>typeof v==='string'&&/^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/.test(v);
const digest=(v:unknown):v is string=>typeof v==='string'&&/^[a-f0-9]{64}$/.test(v);
const hash=(v:Uint8Array)=>createHash('sha256').update(v).digest('hex');
const safe=(v:unknown,max:number,multiline=false):v is string=>typeof v==='string'&&Buffer.byteLength(v)<=max&&!(multiline?/[\u0000-\u0008\u000b\u000c\u000e-\u001f\u007f-\u009f]/u:/[\u0000-\u001f\u007f-\u009f]/u).test(v)&&!/[\uD800-\uDFFF]/u.test(v);
const positive=(v:bigint|undefined)=>v!==undefined&&v>0n;
const abs=(v:string)=>safe(v,4096)&&path.isAbsolute(v);
function disjoint(a:string,b:string){const rel=(x:string,y:string)=>path.relative(x,y);const outside=(x:string)=>x!==''&&(x==='..'||x.startsWith('..'+path.sep)||path.isAbsolute(x));return outside(rel(a,b))&&outside(rel(b,a));}
export async function canonicalNativeIndependentLaunch(scope:Pick<Scope,'executable'|'library'>,configRoot:string,workspaceBase?:string):Promise<NativeIndependentLaunch>{
 const {executable,library}=await canonicalScope({executable:scope.executable,library:scope.library});
 const canonical=async(p:string)=>{demand(abs(p));const actual=await realpath(p);demand(path.resolve(p)===actual&&(await lstat(actual)).isDirectory());return actual};
 const cfg=await canonical(configRoot);demand(path.basename(cfg)==='litshop'&&disjoint(cfg,library));
 const base=workspaceBase?await canonical(workspaceBase):undefined;
 demand(!base||disjoint(base,cfg)&&disjoint(base,library));
 return {executable,library,configRoot:cfg,...(base?{workspaceBase:base}:{})};
}
export interface NativeIndependentHost{
 confirmLaunch(review:Readonly<NativeIndependentLaunchDetails>):Promise<boolean>;
 selectAuth(choices:ReadonlyArray<Readonly<{selectionId:string;name:string}>>):Promise<string|undefined>;
}
interface Pending{id:bigint;method:Method;timer:NodeJS.Timeout;resolve(r:Reply):void;reject(e:Error):void;reviewSeen:boolean;decision?:boolean;request?:NativeIndependentControlRequest;profileName?:string;authSeen:boolean;authDone:boolean}
interface NativeStatus{raw:IndependentAgentStatus;state:NativeIndependentState;history:IndependentChatHistory[]}
export class NativeIndependentAgentClient{
 private current?:Pending;private nextId=1n;private lastHost=0n;private closed=false;private closing?:Promise<void>;private readonly exited:Promise<void>;
 private owner?:string;private catalog?:string;private createAllowed=false;private selection?:ChatRow;private epoch?:string;
 private profileList?:NativeIndependentProfiles;private chatChoices=new Set<ChatRow>();private issued?:IndependentAgentStatus;private last?:NativeStatus;private seenReviews=new Set<string>();
 private callback?:()=>void;
 private constructor(private readonly child:ChildProcessWithoutNullStreams,private readonly host:NativeIndependentHost,private readonly timeout:number){
  this.exited=new Promise(resolve=>child.once('close',()=>resolve()));const decoder=new FrameDecoder(f=>this.receive(f));
  child.stdout.on('data',(b:Buffer)=>{if(!this.closed)try{decoder.feed(b)}catch{this.fail()}});
  child.stdout.once('end',()=>{if(!this.closed)this.fail()});child.stderr.resume();child.stdin.on('error',()=>this.fail());child.once('error',()=>this.fail());child.once('close',()=>this.fail());
 }
 static async connect(approved:NativeIndependentLaunch,host:NativeIndependentHost,signal?:AbortSignal,timeout=120000){
  demand(!signal?.aborted&&Number.isFinite(timeout)&&timeout>=100&&timeout<=120000);
  const exact=await canonicalNativeIndependentLaunch(approved,approved.configRoot,approved.workspaceBase);
  demand(exact.executable===approved.executable&&exact.library===approved.library&&exact.configRoot===approved.configRoot&&exact.workspaceBase===approved.workspaceBase&&!signal?.aborted);
  const argv=['--library',exact.library,'--native-independent-agent-root',exact.configRoot];
  if(exact.workspaceBase)argv.push('--independent-chat-workspace-base',exact.workspaceBase);
  const env:NodeJS.ProcessEnv={};for(const key of ['PATH','SystemRoot','WINDIR','TEMP','TMP','TMPDIR','LANG','LC_ALL','COMSPEC'])if(process.env[key]!==undefined)env[key]=process.env[key];
  env[process.platform==='win32'?'LOCALAPPDATA':'XDG_CONFIG_HOME']=path.dirname(exact.configRoot);
  const child=spawn(exact.executable,argv,{cwd:path.dirname(exact.executable),env,stdio:['pipe','pipe','pipe'],shell:false,windowsHide:true});
  const c=new NativeIndependentAgentClient(child,host,timeout),abort=()=>void c.dispose();signal?.addEventListener('abort',abort,{once:true});
  try{
   const r=await c.exchange({case:'initialize',value:{protocolVersion:1,clientName:'litshop-vscode-native-independent',host:{independentChatOwner:true,nativeIndependentAgentReview:true,nativeIndependentAgentAuth:true}}});
   demand(r.case==='capabilities');const v=r.value;
   demand(v.protocolVersion===1&&!v.nativeResidentOriginalSelection&&!v.nativeResidentVerification&&!v.nativeGraphControl&&!v.nativeOwnerRulesRead&&!v.nativeTaskReplacement&&!v.nativeResearchOwner&&!v.nativeResearchSession&&v.maxFrameBytes===MAX_FRAME&&v.maxPage===64&&v.libraryRead&&v.independentChatRead&&v.independentChatCreate===!!exact.workspaceBase&&uuid(v.independentChatSession)&&v.nativeIndependentAgentOwner&&v.nativeIndependentAgentAuth&&uuid(v.nativeIndependentAgentSession)&&v.independentChatSession!==v.nativeIndependentAgentSession&&!v.independentAgentRuntime&&!v.independentAgentSession&&!v.syntheticAgentRuntime&&!v.syntheticAgentSession&&!v.agentRuntimeBridge&&!v.workspaceBridge&&!v.researchRead&&!v.researchHandoffHistory&&!v.researchEvidence&&!v.researchBoardSignals&&!v.researchProgress&&!v.researchProgressEvents&&!v.researchArchiveOwner&&!v.mutation&&!v.ownerSession&&!v.eventSubscription&&!v.committedEventPoll&&!v.metadataRecovery&&!v.agentSettingsOwner&&!v.inboundMcpOwner&&!signal?.aborted);
   c.owner=v.nativeIndependentAgentSession;c.catalog=v.independentChatSession;c.createAllowed=v.independentChatCreate;return c;
  }catch(e){await c.dispose();throw e}finally{signal?.removeEventListener('abort',abort)}
 }
 get isClosed(){return this.closed}
 get canCreate(){return !this.closed&&this.createAllowed}
 onClose(callback:()=>void){this.callback=callback;if(this.closed)callback()}
 private chatSummary(r:IndependentChatSummary):ChatRow{
  demand(uuid(r.chatId)&&r.revision>0n&&r.messageCount<=8192&&safe(r.title,4096)&&[IndependentWorkspaceState.READY,IndependentWorkspaceState.UNAVAILABLE].includes(r.workspaceState));
  return {id:r.chatId,title:r.title,revision:r.revision.toString(),messageCount:r.messageCount,workspaceReady:r.workspaceState===IndependentWorkspaceState.READY};
 }
 async chats(before?:bigint){
  demand(!this.selection&&this.catalog&&!this.closed);
  const r=await this.exchange({case:'listIndependentChats',value:{ownerSession:this.catalog,before,limit:32}});
  demand(r.case==='independentChatPage');
  const page=decodeIndependentPage({chats:r.value.chats.map(x=>this.chatSummary(x)),hasMore:!!r.value.nextBefore,...(r.value.nextBefore?{nextBefore:r.value.nextBefore.toString()}:{})},before?.toString());
  for(const row of page.chats)Object.freeze(row);this.chatChoices=new Set(page.chats);return page;
 }
 /** The native QuickPick must hold exact rows returned by this owner catalog. */
 async selectChat(row:ChatRow){
  demand(!this.selection&&this.chatChoices.has(row)&&uuid(row.id)&&row.workspaceReady&&!this.closed);
  this.chatChoices.clear();
  const r=await this.exchange({case:'readIndependentChat',value:{ownerSession:this.catalog!,chatId:row.id,expectedRevision:BigInt(row.revision),limit:1}});
  demand(r.case==='independentChatHistory'&&r.value.summary);const exact=this.chatSummary(r.value.summary);
  demand(exact.id===row.id&&exact.revision===row.revision&&exact.title===row.title&&exact.workspaceReady&&exact.messageCount===row.messageCount);
  this.selection=exact;
 }
 async createChat(){
  demand(this.canCreate&&!this.selection&&this.catalog);
  const chatId=randomUUID(),r=await this.exchange({case:'createIndependentChat',value:{ownerSession:this.catalog,chatId}});
  demand(r.case==='independentChatCreated');const row=this.chatSummary(r.value);
  demand(row.id===chatId&&row.workspaceReady&&row.messageCount===0);this.selection=row;
 }
 async profiles(){
  demand(this.selection&&!this.closed&&this.owner&&!this.current);
  this.profileList=undefined;
  const r=await this.exchange({case:'nativeIndependentProfiles',value:{ownerSession:this.owner}});
  demand(r.case==='nativeIndependentProfiles');const p=r.value;
  demand(p.ownerSession===this.owner&&uuid(p.listId)&&p.profiles.length<=64&&new Set(p.profiles.map(x=>x.selectionId)).size===p.profiles.length&&p.profiles.every(x=>uuid(x.selectionId)&&positive(x.profileRevision)&&safe(x.name,256)&&!!x.name.trim()));
  for(const profile of p.profiles)Object.freeze(profile);Object.freeze(p.profiles);this.profileList=p;return p.profiles;
 }
 private validateStatus(s:IndependentAgentStatus,previewTruncated:boolean):NativeIndependentState{
  const prior=this.last?.raw;demand(this.selection&&s.ownerSession===this.owner&&s.chatId===this.selection.id&&uuid(s.viewId)&&s.catalogRevision>=BigInt(this.selection.revision)&&s.messageCount>=this.selection.messageCount&&s.messageCount<=8192&&[Phase.DISCONNECTED,Phase.OPENING,Phase.READY,Phase.RUNNING,Phase.CLOSING,Phase.CLOSED,Phase.FAILED].includes(s.phase)&&[Outcome.UNSPECIFIED,Outcome.COMPLETED,Outcome.CANCELLED,Outcome.INTERRUPTED,Outcome.FAILED,Outcome.CANCELLED_BEFORE_DISPATCH].includes(s.lastOutcome));
  demand(s.sessionEpoch===undefined||uuid(s.sessionEpoch));demand(s.activeTurn===undefined||positive(s.activeTurn));
  demand(s.activeAgentText===undefined||s.activeTurn!==undefined&&safe(s.activeAgentText,64*1024,true));
  demand(!previewTruncated||s.activeAgentText!==undefined);
  demand(!s.canStart||s.workerReaped&&!s.archiveFailed);demand(!s.canSend||s.phase===Phase.READY&&!!s.sessionEpoch&&!s.workerReaped&&!s.archiveFailed);
  demand(!s.canStop||s.phase===Phase.RUNNING&&positive(s.activeTurn)&&!!s.sessionEpoch&&!s.workerReaped);
  demand(!s.canClose||!!s.sessionEpoch&&!s.workerReaped&&[Phase.OPENING,Phase.READY,Phase.RUNNING].includes(s.phase));
  demand(!s.workerReaped||!s.activeTurn&&!s.canSend&&!s.canStop&&!s.canClose);
  // Only epochs obtained from this native host's approved Start receipt may
  // authorize controls or auth callbacks. Never adopt a peer-supplied epoch.
  demand(!s.sessionEpoch||s.sessionEpoch===this.epoch||s.workerReaped&&!s.canSend&&!s.canStop&&!s.canClose);
  if(prior)demand(s.viewId!==prior.viewId&&s.catalogRevision>=prior.catalogRevision&&s.messageCount>=prior.messageCount);
  return {phase:Phase[s.phase].toLowerCase() as NativeIndependentState['phase'],outcome:Outcome[s.lastOutcome].toLowerCase() as NativeIndependentState['outcome'],canStart:s.canStart,canSend:s.canSend,canClose:s.canClose,canStop:s.canStop,archiveFailed:s.archiveFailed,workerReaped:s.workerReaped,activeText:s.activeAgentText,previewTruncated};
 }
 private async history(s:IndependentAgentStatus,more:boolean){
  const old=this.last,unchanged=old&&old.raw.catalogRevision===s.catalogRevision;
  if(unchanged&&!more)return old.history;
  const earlier=unchanged?(old.history.slice()):[];
  const cursor:IndependentChatCursor|undefined=earlier.length?earlier.at(-1)?.next:undefined;
  if(earlier.length&&!cursor)return earlier;
  const r=await this.exchange({case:'readIndependentChat',value:{ownerSession:this.catalog!,chatId:s.chatId,expectedRevision:s.catalogRevision,cursor,limit:32}});
  demand(r.case==='independentChatHistory'&&r.value.summary);const p=r.value,summary=this.chatSummary(p.summary!);
  demand(summary.id===s.chatId&&summary.revision===s.catalogRevision.toString()&&summary.messageCount===s.messageCount&&summary.workspaceReady);
  const page=decodeIndependentHistory({summary,chunks:p.chunks.map(c=>({messageIndex:c.messageIndex,byteOffset:c.byteOffset,human:c.human,text:c.text,messageComplete:c.messageComplete})),...(p.next?{next:{messageIndex:p.next.messageIndex,byteOffset:p.next.byteOffset}}:{})},earlier[0]?.summary??summary,cursor??{messageIndex:0,byteOffset:0});
  const pages=[...earlier,page];demand(pages.length<=256&&pages.reduce((n,q)=>n+q.chunks.reduce((a,c)=>a+Buffer.byteLength(c.text),0),0)<=2*1024*1024);
  return pages;
 }
 async status(more=false):Promise<{state:NativeIndependentState;history:IndependentChatHistory[]}>{
  demand(this.selection&&this.owner&&!this.closed);this.issued=undefined;
  const r=await this.exchange({case:'nativeIndependentStatus',value:{ownerSession:this.owner,chatId:this.selection.id,expectedEpoch:this.epoch}});
  demand(r.case==='nativeIndependentStatus'&&r.value.state);const raw=r.value.state,state=this.validateStatus(raw,r.value.previewTruncated);
  const history=await this.history(raw,more);this.last={state,raw,history};this.issued=structuredClone(raw);return {state,history};
 }
 async control(operation:Intent,text?:string,choice?:NativeIndependentProfileChoice):Promise<NativeIndependentControlResult>{
  const s=this.issued,p=this.profileList;
  demand(s&&this.owner&&this.selection&&!this.closed&&!this.current&&s.chatId===this.selection.id);
  const op={start:Operation.START,send:Operation.SEND,stop:Operation.STOP,close:Operation.CLOSE}[operation];
  demand(operation==='start'?s.canStart&&text===undefined&&p&&choice&&p.profiles.includes(choice):operation==='send'?s.canSend&&validNativeInput(text)&&choice===undefined:operation==='stop'?s.canStop&&text===undefined&&choice===undefined:s.canClose&&text===undefined&&choice===undefined);
  // Native selection object is held in the extension process, never sent
  // through postMessage and never accepted by profile name alone.
  const request=create(NativeIndependentControlRequestSchema,{ownerSession:this.owner,viewId:s.viewId,chatId:s.chatId,expectedCatalogRevision:s.catalogRevision,sessionEpoch:s.sessionEpoch,activeTurn:s.activeTurn,operation:op,...(operation==='send'?{text}:{}),...(operation==='start'?{profile:{listId:p!.listId,selectionId:choice!.selectionId,expectedProfileRevision:choice!.profileRevision}}:{})});
  this.issued=undefined;if(operation==='start')this.profileList=undefined;
  const r=await this.exchange({case:'nativeIndependentControl',value:request},request,choice?.name);
  demand(r.case==='nativeIndependentControlResult');const v=r.value;
  demand(v.applied&&(operation==='send'?positive(v.admittedTurn)&&v.sessionEpoch===undefined:operation==='start'?uuid(v.sessionEpoch)&&v.sessionEpoch!==this.epoch&&v.admittedTurn===undefined:v.admittedTurn===undefined&&v.sessionEpoch===undefined));
  if(v.applied&&operation==='start')this.epoch=v.sessionEpoch;
  return v;
 }
 private exchange(method:Method,request?:NativeIndependentControlRequest,profileName?:string):Promise<Reply>{
  demand(!this.closed&&!this.current&&this.nextId<=BigInt(Number.MAX_SAFE_INTEGER));const id=this.nextId++;
  return new Promise<Reply>((resolve,reject)=>{
   this.current={id,method,request,profileName,resolve,reject,reviewSeen:false,authSeen:false,authDone:false,timer:setTimeout(()=>this.fail(),this.timeout)};
   try{this.write({direction:{case:'applicationRequest',value:{requestId:id,method}}})}catch{this.fail()}
  }).then(r=>{if(r.case==='error')throw new RpcProblem('Native conversation request rejected',r.value.code);return r});
 }
 private write(v:MessageInitShape<typeof FrameSchema>){demand(!this.closed&&this.child.stdin.writable);this.child.stdin.write(encode(v),e=>{if(e)this.fail()})}
 private rememberReview(id:string){demand(uuid(id)&&!this.seenReviews.has(id)&&this.seenReviews.size<8192);this.seenReviews.add(id)}
 private receive(f:Frame){
  const p=this.current;demand(p&&!this.closed);
  if(f.direction.case==='hostRequest'){
   const h=f.direction.value;demand(h.requestId===this.lastHost+1n);this.lastHost=h.requestId;
   if(h.method.case==='reviewNativeIndependentAction'){
    demand(p.method.case==='nativeIndependentControl'&&p.request&&!p.reviewSeen);p.reviewSeen=true;
    const v=h.method.value,request=p.request;this.rememberReview(v.reviewId);
    demand(v.ownerSession===this.owner&&v.chatId===request.chatId&&v.expectedCatalogRevision===request.expectedCatalogRevision&&v.sessionEpoch===request.sessionEpoch&&v.activeTurn===request.activeTurn&&v.operation===request.operation&&v.requestSha256===hash(toBinary(NativeIndependentControlRequestSchema,request))&&v.reviewSha256===hash(toBinary(ReviewNativeIndependentAgentActionSchema,create(ReviewNativeIndependentAgentActionSchema,{...v,reviewSha256:''}))));
    demand(request.operation===Operation.START?!!v.launch&&v.projectedText===undefined&&v.launch.profileRevision===request.profile?.expectedProfileRevision&&v.launch.profileName===p.profileName:request.operation===Operation.SEND?!v.launch&&safe(v.projectedText,448*1024,true):!v.launch&&v.projectedText===undefined);
    void this.actionReview(p,h.requestId,v);return;
   }
   if(h.method.case==='reviewNativeIndependentAuth'){
    demand(p.method.case==='nativeIndependentStatus'&&this.epoch&&p.method.value.expectedEpoch===this.epoch&&!p.authSeen);p.authSeen=true;
    const v=h.method.value;this.rememberReview(v.reviewId);
    demand(v.ownerSession===this.owner&&v.chatId===this.selection?.id&&v.sessionEpoch===this.epoch&&v.reviewSha256===hash(toBinary(ReviewNativeIndependentAgentAuthSchema,create(ReviewNativeIndependentAgentAuthSchema,{...v,reviewSha256:''})))&&v.choices.length>0&&v.choices.length<=64&&new Set(v.choices.map(x=>x.selectionId)).size===v.choices.length&&v.choices.every(x=>uuid(x.selectionId)&&safe(x.name,256)&&!!x.name.trim()));
    void this.authReview(p,h.requestId,v);return;
   }
   demand(false);
  }
  demand(f.direction.case==='applicationResponse');const r=f.direction.value;demand(r.requestId===p.id&&r.result.case!==undefined);
  if(r.result.case==='nativeIndependentControlResult')demand(p.request&&r.result.value.applied&&p.reviewSeen&&p.decision===true);
  if(p.authSeen)demand(p.authDone);
  this.current=undefined;clearTimeout(p.timer);p.resolve(r.result);
 }
 private async actionReview(p:Pending,id:bigint,v:ReviewNativeIndependentAgentAction){
  let approved=false;
  try{
   if(v.launch){
    const l=v.launch;
    demand(safe(l.profileName,256)&&abs(l.program)&&digest(l.executableSha256)&&abs(l.workspace)&&(l.workingDirectory===undefined||abs(l.workingDirectory)&&l.workingDirectory===l.workspace)&&l.argv.length<=128&&l.argv.every(x=>safe(x,4096))&&l.environmentRefs.length<=32&&l.environmentRefs.every(x=>safe(x,128)&&/^[A-Za-z0-9_]+$/.test(x))&&safe(l.networkSummary,32*1024)&&l.auxiliaryInputs.length<=16&&l.auxiliaryInputs.every(x=>abs(x.path)&&digest(x.sha256))&&l.configChoices.length<=32&&l.configChoices.every(x=>safe(x.id,256)&&(x.value.case==='boolean'||x.value.case==='select'&&safe(x.value.value,256)))&&(l.customPrompt===undefined||safe(l.customPrompt,8192,true))&&!l.osContained&&l.timeoutSeconds>0n&&l.timeoutSeconds<=3600n);
    approved=await this.host.confirmLaunch(Object.freeze(structuredClone(l)))===true;
   }else approved=true; // an exact already admitted native user click, not a token-only request
  }catch{}
  if(this.closed||this.current!==p)return;
  p.decision=approved;
  try{this.write({direction:{case:'hostResponse',value:{requestId:id,result:{case:'nativeIndependentActionDecision',value:{reviewId:v.reviewId,requestSha256:v.requestSha256,reviewSha256:v.reviewSha256,approved}}}}})}catch{this.fail()}
 }
 private async authReview(p:Pending,id:bigint,v:ReviewNativeIndependentAgentAuth){
  let selectedId:string|undefined;
  try{const picked=await this.host.selectAuth(Object.freeze(v.choices.map(c=>Object.freeze({selectionId:c.selectionId,name:c.name}))));
   if(v.choices.some(c=>c.selectionId===picked))selectedId=picked;
  }catch{}
  if(this.closed||this.current!==p)return;
  p.authDone=true;
  try{this.write({direction:{case:'hostResponse',value:{requestId:id,result:{case:'nativeIndependentAuthDecision',value:{reviewId:v.reviewId,reviewSha256:v.reviewSha256,selectedId}}}}})}catch{this.fail()}
 }
 private fail(){
  if(this.current){const p=this.current;this.current=undefined;clearTimeout(p.timer);p.reject(new RpcProblem('Native conversation transport unavailable'))}
  void this.dispose()
 }
 dispose(){
  if(this.closing)return this.closing;this.closed=true;this.owner=undefined;this.catalog=undefined;this.issued=undefined;this.profileList=undefined;
  if(this.current){const p=this.current;this.current=undefined;clearTimeout(p.timer);p.reject(new RpcProblem('Native conversation closed'))}
  this.child.stdin.end();const term=setTimeout(()=>{if(this.child.exitCode===null&&this.child.signalCode===null)this.child.kill()},12000),kill=setTimeout(()=>{if(this.child.exitCode===null&&this.child.signalCode===null)this.child.kill('SIGKILL')},13500);
  this.closing=this.exited.finally(()=>{clearTimeout(term);clearTimeout(kill);this.callback?.()});return this.closing;
 }
}
