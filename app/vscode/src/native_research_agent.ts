import {projectNativeOwnerRules,mainTaskRulesWitness} from './native_owner_rules_model';
import {NativeOwnerRuleLevel,NativeOwnerRuleScopeSchema} from '../../../crates/litshop-rpc/proto/generated/ts/litshop/application/v1/application_pb';
// Dedicated native owner stdio. The application read client and HTTP preview
// cannot enable this lane. Every operation uses an exact consumed daemon view
// plus native reverse review; never infer an epoch, admission or permission.
import {spawn,type ChildProcessWithoutNullStreams} from 'node:child_process';
import {createHash} from 'node:crypto';
import {realpath,lstat} from 'node:fs/promises';
import path from 'node:path';
import {create,toBinary,type MessageInitShape} from '@bufbuild/protobuf';
import {originalListRequest,validateOriginalList,validateOriginalDisplay} from './native_resident_original_model';
import {NativeResidentOriginalOpenRequestSchema,type NativeResidentOriginalList,type NativeResidentOriginalDisplay} from '../../../crates/litshop-rpc/proto/generated/ts/litshop/application/v1/application_pb';
import {validateResidentView,residentRequest,validateResidentReview,validateResidentOutcome,type ResidentAction} from './native_resident_model';
import {NativeResidentControlRequestSchema,ReviewNativeResidentActionSchema,type NativeResidentView,type NativeResidentControlRequest,type ReviewNativeResidentAction,type NativeResidentControlResult,type NativeResidentReference,type NativeIndependentLaunchDetails} from '../../../crates/litshop-rpc/proto/generated/ts/litshop/application/v1/application_pb';
import {validateGraphView,graphRequest,validateGraphReview,validateGraphOutcome,type GraphAction} from './native_graph_model';
import {validReplacementDraft,validReplacementWitness,validateReplacementReview,validateReplacementResult,type ReplacementWitness} from './native_task_replacement_model';
import {NativeTaskReplacementRequestSchema,type NativeTaskReplacementDraft,type NativeTaskReplacementRequest,type ReviewNativeTaskReplacement,type NativeTaskReplacementResult} from '../../../crates/litshop-rpc/proto/generated/ts/litshop/application/v1/application_pb';
import {canonicalScope,FrameDecoder,encode,MAX_FRAME,RpcProblem,type Scope} from './rpc';
import {ApplicationRequestSchema,FrameSchema,NativeResearchScopeSchema,NativeResearchControlRequestSchema,NativeGraphControlRequestSchema,ReviewNativeGraphActionSchema,NativeResearchWorkflowSchema,ReviewNativeResearchActionSchema,NativeResearchTarget as Target,NativeResearchOperation as Operation,IndependentAgentPhase as Phase,NativeResearchConnectionFailure as ConnectionFailure,ResearchRole,type ApplicationResponse,type Frame,type NativeResearchScope,type NativeResearchProfiles,type NativeResearchProfileChoice,type NativeResearchStatus as Status,type NativeResearchControlRequest,type ReviewNativeResearchAction,type NativeResearchWorkflow,type NativeResearchControlResult,type NativeGraphView,type NativeGraphControlRequest,type ReviewNativeGraphAction,type NativeGraphControlResult} from '../../../crates/litshop-rpc/proto/generated/ts/litshop/application/v1/application_pb';
import {validNativeResearchInput,isReservedNewTaskCommand} from '../../../ui/webview/src/native-research-contract';
import type {NativeResearchStatus,NativeResearchOperation,NativeResearchMessage} from '../../../ui/webview/src/native-research-contract';
import type {Role} from '../../../ui/webview/src/contracts';
import type {NativeResearchPort} from './native_research_bridge';
import {decodeIndependentHistory,type IndependentChatHistory,type IndependentChatCursor} from '../../../ui/webview/src/browser-host';
import {appendStandaloneHistory,type StandaloneHistory} from '../../../ui/webview/src/chat-history-assembly';
export type NativeResearchLaunch={executable:string;library:string;projectRoot:string;configRoot:string};
export type NativeResearchSelection={kind:'coordinator';title:string;role:'coordinator'}|{kind:'manual';title:string;role:Exclude<Role,'coordinator'>;taskId:string;taskRevision:bigint;replacementWitness?:ReplacementWitness};
export type ResearchProject={id:string;generation:bigint};
export type MainHistoryRead={title?:string;summary?:string;todos?:NativeResearchStatus['todos'];messages:NativeResearchMessage[];historyIssue?:NativeResearchStatus['historyIssue']};
export interface NativeResearchHost{
 confirmLaunch(review:Readonly<ReviewNativeResearchAction>):Promise<boolean>;
 readonly nativeOriginalEditor?:boolean;
 confirmResident?(review:Readonly<ReviewNativeResidentAction>,view:Readonly<NativeResidentView>):Promise<boolean>;
 confirmGraph?(review:Readonly<ReviewNativeGraphAction>,view:Readonly<NativeGraphView>):Promise<boolean>;
 confirmReplacement?(review:Readonly<ReviewNativeTaskReplacement>):Promise<boolean>;
 chooseWorkflow():Promise<NativeResearchWorkflow|undefined>;
 readMainHistory(status:Readonly<Status>):Promise<MainHistoryRead>;
}
type Method=NonNullable<MessageInitShape<typeof ApplicationRequestSchema>['method']>;type Reply=ApplicationResponse['result'];
interface Pending{id:bigint;method:Method;timer:NodeJS.Timeout;resolve:(r:Reply)=>void;reject:(e:Error)=>void;request?:NativeResearchControlRequest;profile?:NativeResearchProfileChoice;graphRequest?:NativeGraphControlRequest;graphView?:NativeGraphView;graphReview?:ReviewNativeGraphAction;residentRequest?:NativeResidentControlRequest;residentView?:NativeResidentView;residentReview?:ReviewNativeResidentAction;residentKnown?:NativeResidentReference[];replacementRequest?:NativeTaskReplacementRequest;replacementWitness?:ReplacementWitness;replacementReview?:ReviewNativeTaskReplacement;reviewSeen:boolean;approved?:boolean}
const demand:(v:unknown)=>asserts v=v=>{if(!v)throw new RpcProblem('Native research scope or receipt changed')};
const uuid=(v:unknown):v is string=>typeof v==='string'&&/^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/.test(v);
const canonicalId=(v:unknown):v is string=>typeof v==='string'&&v!=='00000000-0000-0000-0000-000000000000'&&/^[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}$/.test(v);
const digest=(v:unknown):v is string=>typeof v==='string'&&/^[a-f0-9]{64}$/.test(v);
const hash=(v:Uint8Array)=>createHash('sha256').update(v).digest('hex');
const positive=(v:bigint|undefined)=>v!==undefined&&v>0n;
const safe=(v:unknown,max:number,multiline=false):v is string=>typeof v==='string'&&Buffer.byteLength(v)<=max&&!(multiline?/[\u0000-\u0008\u000b\u000c\u000e-\u001f\u007f-\u009f]/u:/[\u0000-\u001f\u007f-\u009f]/u).test(v)&&!/[\uD800-\uDFFF]/u.test(v);
const abs=(v:string)=>safe(v,4096)&&path.isAbsolute(v);
const disjoint=(a:string,b:string)=>{const out=(s:string)=>s!==''&&(s==='..'||s.startsWith('..'+path.sep)||path.isAbsolute(s));return out(path.relative(a,b))&&out(path.relative(b,a))};
const sameScope=(a:NativeResearchScope|undefined,b:NativeResearchScope)=>!!a&&a.ownerSession===b.ownerSession&&a.projectId===b.projectId&&a.projectGeneration===b.projectGeneration&&a.target===b.target&&a.taskId===b.taskId&&a.taskRevision===b.taskRevision;
const sameWorkflow=(a:NativeResearchWorkflow|undefined,b:NativeResearchWorkflow|undefined)=>a===undefined?b===undefined:!!b&&a.metadata===b.metadata&&a.checklist===b.checklist&&a.delegate===b.delegate&&a.resultProposal===b.resultProposal;
const roles:Record<Exclude<Role,'coordinator'>,ResearchRole>={executor:ResearchRole.EXECUTOR,verifier:ResearchRole.VERIFIER,reviewer:ResearchRole.REVIEWER,writer:ResearchRole.WRITER,researcher:ResearchRole.RESEARCHER};
export async function canonicalNativeResearchLaunch(scope:Pick<Scope,'executable'|'library'|'researchBase'>,projectRoot:string,configRoot:string):Promise<NativeResearchLaunch>{
 const {executable,library,researchBase}=await canonicalScope(scope);
 const directory=async(p:string)=>{demand(abs(p));const actual=await realpath(p);demand(actual===path.resolve(p)&&(await lstat(actual)).isDirectory());return actual};
 const cfg=await directory(configRoot),project=await directory(projectRoot);
 const relative=researchBase?path.relative(researchBase,project):'';
 demand(researchBase!==undefined&&relative!==''&&!relative.startsWith('..'+path.sep)&&relative!=='..'&&!path.isAbsolute(relative)&&path.basename(cfg)==='litshop'&&disjoint(cfg,library)&&disjoint(cfg,project)&&disjoint(library,project));
 return {executable,library,projectRoot:project,configRoot:cfg};
}
export class NativeResearchAgentClient implements NativeResearchPort<NativeResearchProfileChoice>{
 // Retain ownership even if startup fails or a panel closes while actual
 // actors are still reaping. Never launch a second writer for this root.
 private static readonly actors=new Map<string,ChildProcessWithoutNullStreams>();
 private didExit=false;
 private pending?:Pending;private nextId=1n;private lastHost=0n;private closed=false;private closing?:Promise<void>;private readonly exited:Promise<void>;private callback?:()=>void;
 private rulesReadable=false;private originalEnabled=false;private originalIssued?:NativeResidentOriginalList;private residentEnabled=false;private residentIssued?:NativeResidentView;private residentKnown:NativeResidentReference[]=[];private replacementEnabled=false;private graphEnabled=false;private graphIssued?:NativeGraphView;private owner?:string;private selection?:NativeResearchSelection;private scope?:NativeResearchScope;private profileList?:NativeResearchProfiles;private issued?:Status;private views=new Map<string,Status>();private epochs=new Map<string,string>();private reviews=new Set<string>();
 private mainHistory?:{key:string;result:MainHistoryRead;sampledAt:number};private manualHistory?:{id:string;revision:bigint;history:StandaloneHistory};
 private constructor(private readonly child:ChildProcessWithoutNullStreams,private readonly host:NativeResearchHost,private readonly project:ResearchProject,private readonly projectRoot:string,private readonly configRoot:string,private readonly timeout:number){
  this.exited=new Promise(resolve=>child.once('close',()=>{this.didExit=true;if(NativeResearchAgentClient.actors.get(this.projectRoot)===child)NativeResearchAgentClient.actors.delete(this.projectRoot);resolve();this.callback?.()}));const decoder=new FrameDecoder(f=>this.receive(f));
  child.stdout.on('data',(b:Buffer)=>{if(!this.closed)try{decoder.feed(b)}catch{this.fail()}});child.stdout.once('end',()=>{if(!this.closed)this.fail()});child.stderr.resume();child.stdin.on('error',()=>this.fail());child.once('error',()=>this.fail());child.once('close',()=>{if(!this.closed)this.fail()});
 }
 static async connect(approved:NativeResearchLaunch,reviewedBase:string,project:ResearchProject,host:NativeResearchHost,signal?:AbortSignal,timeout=120000){
  demand(!signal?.aborted&&canonicalId(project.id)&&positive(project.generation)&&Number.isFinite(timeout)&&timeout>=100&&timeout<=120000);
  const exact=await canonicalNativeResearchLaunch({executable:approved.executable,library:approved.library,researchBase:reviewedBase},approved.projectRoot,approved.configRoot);
  demand(exact.executable===approved.executable&&exact.library===approved.library&&exact.projectRoot===approved.projectRoot&&exact.configRoot===approved.configRoot&&!signal?.aborted);
  const env:NodeJS.ProcessEnv={};for(const key of ['PATH','SystemRoot','WINDIR','TEMP','TMP','TMPDIR','LANG','LC_ALL','COMSPEC'])if(process.env[key]!==undefined)env[key]=process.env[key];env[process.platform==='win32'?'LOCALAPPDATA':'XDG_CONFIG_HOME']=path.dirname(exact.configRoot);
  if(NativeResearchAgentClient.actors.has(exact.projectRoot))throw new RpcProblem('The previous research owner is still running or reaping');
  const child=spawn(exact.executable,['--library',exact.library,'--native-research-root',exact.projectRoot,'--native-research-config-root',exact.configRoot,'--native-research-project-id',project.id,'--native-research-project-generation',project.generation.toString()],{cwd:path.dirname(exact.executable),env,stdio:['pipe','pipe','pipe'],shell:false,windowsHide:true});
  NativeResearchAgentClient.actors.set(exact.projectRoot,child);
  const c=new NativeResearchAgentClient(child,host,Object.freeze({...project}),exact.projectRoot,exact.configRoot,timeout),abort=()=>void c.dispose();signal?.addEventListener('abort',abort,{once:true});
  try{
   const r=await c.exchange({case:'initialize',value:{protocolVersion:1,clientName:'litshop-vscode-native-research',host:{nativeResearchReview:true,nativeOwnerRulesRead:true,nativeTaskReplacementReview:!!host.confirmReplacement,nativeGraphReview:!!host.confirmGraph,nativeResidentReview:!!host.confirmResident,nativeResidentOriginalEditor:!!host.confirmResident&&host.nativeOriginalEditor===true}}});demand(r.case==='capabilities');const v=r.value;
   demand(v.protocolVersion===1&&v.maxFrameBytes===MAX_FRAME&&v.maxPage===64&&v.libraryRead&&v.nativeResearchOwner&&uuid(v.nativeResearchSession)&&!v.researchRead&&!v.researchProgress&&!v.researchProgressSession&&!v.researchCoordinatorProgress&&!v.researchCoordinatorHistory&&!v.researchTaskHistory&&!v.researchHandoffHistory&&!v.researchEvidence&&!v.researchBoardSignals&&!v.researchArchiveOwner&&!v.researchArchiveSession&&!v.researchProgressEvents&&!v.agentSettingsOwner&&!v.agentSettingsSession&&!v.inboundMcpOwner&&!v.inboundMcpSession&&!v.independentChatRead&&!v.independentChatCreate&&!v.independentChatSession&&!v.independentAgentRuntime&&!v.independentAgentSession&&!v.nativeIndependentAgentOwner&&!v.nativeIndependentAgentSession&&!v.nativeIndependentAgentAuth&&!v.syntheticAgentRuntime&&!v.syntheticAgentSession&&!v.mutation&&!v.ownerSession&&!v.eventSubscription&&!v.committedEventPoll&&!v.metadataRecovery&&!v.workspaceBridge&&!v.agentRuntimeBridge&&!signal?.aborted);
   demand((!v.nativeTaskReplacement||!!host.confirmReplacement)&&(!v.nativeGraphControl||!!host.confirmGraph)&&(!v.nativeResidentVerification||!!host.confirmResident)&&(!v.nativeResidentOriginalSelection||v.nativeResidentVerification&&!!host.confirmResident&&host.nativeOriginalEditor===true));c.rulesReadable=v.nativeOwnerRulesRead;c.replacementEnabled=v.nativeTaskReplacement;c.originalEnabled=v.nativeResidentOriginalSelection;c.residentEnabled=v.nativeResidentVerification;c.graphEnabled=v.nativeGraphControl;c.owner=v.nativeResearchSession;return c;
  }catch(error){await c.dispose();throw error}finally{signal?.removeEventListener('abort',abort)}
 }
 get isClosed(){return this.closed}
 get canOpenOriginalSource(){return this.originalEnabled&&this.canControlResident}
 get canControlResident(){return this.residentEnabled&&this.scope?.target===Target.MAIN&&!this.closed}
 get canControlGraph(){return this.graphEnabled&&this.scope?.target===Target.MAIN&&!this.closed}
 get canReplaceTask(){return this.replacementEnabled&&this.scope?.target===Target.MANUAL&&this.selection?.kind==='manual'&&!!this.selection.replacementWitness&&!this.closed&&this.issued?.canReplace===true}
 get workerExited(){return this.didExit}
 whenExited(){return this.exited}
 onClose(callback:()=>void){this.callback=callback;if(this.didExit)callback()}
 /** Only a native project/task picker calls this. No WebView selection path. */
 select(selection:NativeResearchSelection){
  this.graphIssued=undefined;this.originalIssued=undefined;this.residentIssued=undefined;this.residentKnown=[];
  demand(this.owner&&!this.closed&&!this.pending&&safe(selection.title,512)&&!!selection.title.trim()&&(selection.kind==='coordinator'?selection.role==='coordinator':canonicalId(selection.taskId)&&positive(selection.taskRevision)&&selection.role in roles));
  this.selection=Object.freeze(structuredClone(selection));this.scope=create(NativeResearchScopeSchema,{ownerSession:this.owner,projectId:this.project.id,projectGeneration:this.project.generation,target:selection.kind==='coordinator'?Target.MAIN:Target.MANUAL,...(selection.kind==='manual'?{taskId:selection.taskId,taskRevision:selection.taskRevision}:{})});
  this.issued=undefined;this.profileList=undefined;this.manualHistory=undefined;
 }
 /** No arbitrary WebView scope: only the exact selected native owner
  * project and, when selected, the held historical task revision. */
 async readOwnerRules(configRoot:string,projectTitle:string,coordinatorTitle:string){
  if(!this.rulesReadable||this.closed||configRoot!==this.configRoot||!this.scope||!this.selection||this.pending)return [];
  const held=this.scope,selection=this.selection;
  const witness=selection.kind==='manual'?{taskId:selection.taskId,taskRevision:selection.taskRevision}:mainTaskRulesWitness(held,this.issued);
  const base={ownerSession:held.ownerSession,projectId:held.projectId,projectGeneration:held.projectGeneration};
  const projectScope=create(NativeOwnerRuleScopeSchema,{...base,level:NativeOwnerRuleLevel.RESEARCH});
  const read=async(scope:typeof projectScope,title:string)=>{
   try{const r=await this.exchange({case:'nativeOwnerRulesRead',value:{scope}});demand(r.case==='nativeOwnerRulesView'&&held===this.scope&&selection===this.selection);return projectNativeOwnerRules(scope,r.value,title)}
   catch(e){if(!(e instanceof RpcProblem&&e.code!==undefined))await this.dispose();throw e}
  };
  const rows=[];
  try{rows.push(await read(projectScope,projectTitle))}catch(e){if(this.closed||held!==this.scope)throw e}
  if(witness&&held===this.scope&&!this.closed){
   const taskScope=create(NativeOwnerRuleScopeSchema,{...base,level:NativeOwnerRuleLevel.TASK,...witness});
   try{rows.push(await read(taskScope,selection.kind==='manual'?selection.title:coordinatorTitle))}catch(e){if(this.closed||held!==this.scope)throw e}
  }
  return held===this.scope&&selection===this.selection?rows:[];
 }
 private key(){demand(this.scope);return this.scope.target===Target.MAIN?'main':this.scope.taskId!+':'+this.scope.taskRevision!}
 async choices(){
  demand(this.scope&&this.selection&&!this.closed&&!this.pending);this.profileList=undefined;
  const r=await this.exchange({case:'nativeResearchProfiles',value:{scope:this.scope}});demand(r.case==='nativeResearchProfiles');const p=r.value;
  demand(sameScope(p.scope,this.scope)&&uuid(p.listId)&&p.profiles.length<=64&&new Set(p.profiles.map(x=>x.selectionId)).size===p.profiles.length&&p.profiles.every(x=>uuid(x.selectionId)&&positive(x.profileRevision)&&safe(x.name,256)&&!!x.name.trim()&&(this.selection!.kind==='coordinator'?x.role===ResearchRole.COORDINATOR:x.role===ResearchRole.UNSPECIFIED)));
  for(const item of p.profiles)Object.freeze(item);Object.freeze(p.profiles);this.profileList=p;return p.profiles;
 }
 private validateStatus(s:Status){
  demand(this.scope&&sameScope(s.scope,this.scope)&&uuid(s.viewId)&&positive(s.revision)&&Object.values(Phase).filter(x=>typeof x==='number').includes(s.phase)&&s.phase!==Phase.UNSPECIFIED);
  demand(s.conversationId===undefined||canonicalId(s.conversationId));demand(s.sessionEpoch===undefined||uuid(s.sessionEpoch));demand(s.activeTurn===undefined||positive(s.activeTurn));demand(s.completedTurn===undefined||positive(s.completedTurn));
  demand(s.previewText===undefined||s.phase===Phase.RUNNING&&safe(s.previewText,64*1024,true));demand(!s.previewTruncated||s.phase===Phase.RUNNING);
  demand(s.canReplace===undefined||this.replacementEnabled&&this.scope.target===Target.MANUAL);
  demand(!s.canReplace||this.replacementEnabled&&this.scope.target===Target.MANUAL&&this.selection?.kind==='manual'&&!!this.selection.replacementWitness&&validReplacementWitness(this.selection.replacementWitness)&&this.selection.replacementWitness.taskId===this.scope.taskId&&this.selection.replacementWitness.revision===this.scope.taskRevision&&this.selection.replacementWitness.role.role===roles[this.selection.role]&&s.workerReaped&&!s.archiveFailed&&!s.activeTurn&&!s.canSend&&!s.canStop&&!s.canClose);
  demand(!s.canStart||s.workerReaped&&!s.archiveFailed);demand(!s.canSend||s.phase===Phase.READY&&!!s.sessionEpoch&&!s.workerReaped&&!s.activeTurn&&!s.archiveFailed);demand(!s.canStop||s.phase===Phase.RUNNING&&!!s.sessionEpoch&&positive(s.activeTurn)&&!s.workerReaped);demand(!s.canClose||!!s.sessionEpoch&&!s.workerReaped&&[Phase.OPENING,Phase.READY,Phase.RUNNING].includes(s.phase));demand(!s.canReclaim||this.scope.target===Target.MANUAL&&!s.archiveFailed);demand(!s.workerReaped||!s.canSend&&!s.canStop&&!s.canClose&&!s.activeTurn);
  demand((s.connectionFailure===ConnectionFailure.UNSPECIFIED||s.phase===Phase.FAILED&&[ConnectionFailure.LAUNCH,ConnectionFailure.HANDSHAKE,ConnectionFailure.NATIVE_TOOLS_UNAVAILABLE,ConnectionFailure.AUTHENTICATION_REQUIRED,ConnectionFailure.AUTHENTICATION_UNAVAILABLE,ConnectionFailure.AUTHENTICATION_DECLINED,ConnectionFailure.AUTHENTICATION_FAILED,ConnectionFailure.LOAD_UNSUPPORTED,ConnectionFailure.RESUME_UNSUPPORTED,ConnectionFailure.CONFIG_REJECTED,ConnectionFailure.ATTACH].includes(s.connectionFailure))&&s.historyMessageCount<=8192&&(s.historyRevision===undefined?s.historyMessageCount===0:this.scope.target===Target.MANUAL&&positive(s.historyRevision)&&canonicalId(s.conversationId))&&[0,1,2,3,4].includes(s.reclaimState)&&(s.reclaimState===0?s.reclaimId===undefined:this.scope.target===Target.MANUAL&&uuid(s.reclaimId)));
  demand(!s.sessionEpoch||s.sessionEpoch===this.epochs.get(this.key())||s.workerReaped&&!s.canSend&&!s.canStop&&!s.canClose);demand(!(s.canSend||s.canStop||s.canClose)&&!s.sessionEpoch||s.conversationId!==undefined||s.phase===Phase.OPENING);
  const prior=this.views.get(this.key());if(prior)demand(s.viewId!==prior.viewId);this.views.set(this.key(),structuredClone(s));
 }
 private async readMain(s:Status):Promise<MainHistoryRead>{
  if(!s.conversationId)return {messages:[]};
  const key=[s.conversationId,s.revision,s.completedTurn??'',s.phase].join(':');if(this.mainHistory?.key===key&&(!this.mainHistory.result.historyIssue||this.mainHistory.result.historyIssue==='limited'||Date.now()-this.mainHistory.sampledAt<1000))return this.mainHistory.result;
  let result:MainHistoryRead;try{result=await this.host.readMainHistory(Object.freeze(structuredClone(s)))}catch{result={messages:[],historyIssue:'unavailable'}}
  this.mainHistory={key,result,sampledAt:Date.now()};return result;
 }
 // Manual history adapter implemented below with the exact additive tag153.
 private async readManual(s:Status,more:boolean):Promise<Pick<NativeResearchStatus,'messages'|'hasMore'|'historyIssue'>>{
  if(!s.conversationId)return {messages:[],hasMore:false};
  // A valid historical read is distinct from an actor's live preview.
  if(s.historyRevision===undefined)return {messages:[],hasMore:false,historyIssue:'unavailable'};
  const unchanged=this.manualHistory?.id===s.conversationId&&this.manualHistory.revision===s.historyRevision;
  let history=unchanged?this.manualHistory?.history:undefined;
  if(history&&(!more||!history.next))return {messages:history.messages.map(m=>({human:m.human,text:m.text,complete:m.complete})),hasMore:!!history.next};
  const cursor:IndependentChatCursor=history?.next??{messageIndex:0,byteOffset:0};
  const r=await this.exchange({case:'nativeResearchHistory',value:{scope:this.scope!,conversationId:s.conversationId,expectedRevision:s.historyRevision,cursor,limit:32}});
  demand(r.case==='nativeResearchHistory'&&sameScope(r.value.scope,this.scope!)&&r.value.history?.summary);const p=r.value.history,summary=p.summary!;
  demand(summary.chatId===s.conversationId&&summary.revision===s.historyRevision&&summary.messageCount===s.historyMessageCount&&summary.workspaceState===2);
  const decoded:IndependentChatHistory=decodeIndependentHistory({summary:{id:summary.chatId,title:summary.title,revision:summary.revision.toString(),messageCount:summary.messageCount,workspaceReady:false},chunks:p.chunks.map(c=>({messageIndex:c.messageIndex,byteOffset:c.byteOffset,human:c.human,text:c.text,messageComplete:c.messageComplete})),...(p.next?{next:{messageIndex:p.next.messageIndex,byteOffset:p.next.byteOffset}}:{})},history?.summary??{id:summary.chatId,title:summary.title,revision:summary.revision.toString(),messageCount:summary.messageCount,workspaceReady:false},cursor);
  history=appendStandaloneHistory(history,decoded);this.manualHistory={id:s.conversationId,revision:s.historyRevision,history};
  return {messages:history.messages.map(m=>({human:m.human,text:m.text,complete:m.complete})),hasMore:!!history.next};
 }
 async status(more=false):Promise<NativeResearchStatus>{
  demand(this.scope&&this.selection&&!this.closed&&!this.pending);this.issued=undefined;
  const r=await this.exchange({case:'nativeResearchStatus',value:{scope:this.scope}});demand(r.case==='nativeResearchStatus');const s=r.value;this.validateStatus(s);
  const selected=this.selection;const h:MainHistoryRead&{hasMore:boolean}=selected.kind==='coordinator'?{...(await this.readMain(s)),hasMore:false}:await this.readManual(s,more);
  demand(this.selection===selected&&!this.closed);this.issued=structuredClone(s);
  const failure=s.connectionFailure===ConnectionFailure.UNSPECIFIED?undefined:ConnectionFailure[s.connectionFailure].toLowerCase() as NativeResearchStatus['state']['connectionFailure'];
  const reclaim=({1:'requested',2:'approved',3:'rejected',4:'consumed'} as const)[s.reclaimState as 1|2|3|4];
  return {...h,kind:selected.kind,role:selected.role,...(selected.kind==='coordinator'&&this.canControlResident?{canControlResident:true}:{}),...(selected.kind==='coordinator'&&this.canControlGraph?{canControlGraph:true}:{}),...(selected.kind==='manual'&&this.canReplaceTask?{canReplaceTask:true}:{}),title:h.title??selected.title,state:{phase:Phase[s.phase].toLowerCase() as NativeResearchStatus['state']['phase'],canStart:s.canStart,canSend:s.canSend,canStop:s.canStop,canClose:s.canClose,canReclaim:s.canReclaim,archiveFailed:s.archiveFailed,workerReaped:s.workerReaped,activeText:s.previewText,previewTruncated:s.previewTruncated,...(reclaim?{reclaim}:{}),...(failure?{connectionFailure:failure}:{})}};
 }
 async control(operation:Exclude<NativeResearchOperation,'refresh'|'more'|'graph'|'resident'|'newtask'>,text?:string,choice?:NativeResearchProfileChoice):Promise<NativeResearchControlResult>{
  const s=this.issued,p=this.profileList;demand(s&&this.scope&&!this.closed&&!this.pending&&sameScope(s.scope,this.scope));
  demand(operation==='start'?s.canStart&&text===undefined&&p&&choice&&p.profiles.includes(choice):operation==='send'?s.canSend&&validNativeResearchInput(text)&&!isReservedNewTaskCommand(text)&&choice===undefined:operation==='reclaim'?s.canReclaim&&safe(text,1024)&&Array.from(text).length<=128&&!!text.trim()&&choice===undefined:operation==='stop'?s.canStop&&text===undefined&&choice===undefined:s.canClose&&text===undefined&&choice===undefined);
  let workflow:NativeResearchWorkflow|undefined;
  if(operation==='start'&&this.scope.target===Target.MAIN){workflow=await this.host.chooseWorkflow();if(!workflow)throw new RpcProblem('Native research start cancelled',-32152);demand(this.issued===s&&!this.closed);workflow=create(NativeResearchWorkflowSchema,workflow)}
  const req=create(NativeResearchControlRequestSchema,{scope:this.scope,viewId:s.viewId,expectedRevision:s.revision,sessionEpoch:s.sessionEpoch,activeTurn:s.activeTurn,operation:{start:Operation.START,send:Operation.SEND,stop:Operation.STOP,close:Operation.CLOSE,reclaim:Operation.RECLAIM}[operation],...((operation==='send'||operation==='reclaim')?{text}:{}),...(operation==='start'?{profile:{listId:p!.listId,selectionId:choice!.selectionId,expectedProfileRevision:choice!.profileRevision},...(workflow?{workflow}:{})}:{})});
  this.issued=undefined;if(operation==='start')this.profileList=undefined;
  const r=await this.exchange({case:'nativeResearchControl',value:req},req,choice);demand(r.case==='nativeResearchControlResult');const v=r.value;
  demand(v.applied&&(!v.historyPending||operation==='send'&&this.scope.target===Target.MAIN&&!v.historyPersisted)&&(operation==='start'?uuid(v.sessionEpoch)&&v.sessionEpoch!==this.epochs.get(this.key())&&v.admittedTurn===undefined&&v.reclaimId===undefined:operation==='send'?positive(v.admittedTurn)&&v.sessionEpoch===undefined&&v.reclaimId===undefined:operation==='reclaim'?uuid(v.reclaimId)&&v.sessionEpoch===undefined&&v.admittedTurn===undefined:v.sessionEpoch===undefined&&v.admittedTurn===undefined&&v.reclaimId===undefined));
  if(operation==='start')this.epochs.set(this.key(),v.sessionEpoch!);return v;
 }
 async residentView(after=0n,limit=32,referenceOffset=0,referenceLimit=64):Promise<NativeResidentView>{
  demand(this.canControlResident&&this.scope&&!this.pending&&after>=0n&&Number.isInteger(limit)&&limit>=0&&limit<=32&&Number.isInteger(referenceOffset)&&referenceOffset>=0&&referenceOffset<=0xffffffff&&Number.isInteger(referenceLimit)&&referenceLimit>=1&&referenceLimit<=256);
  const prior=this.residentIssued;this.residentIssued=undefined;if(referenceOffset===0)this.residentKnown=[];
  const reply=await this.exchange({case:'nativeResidentView',value:{scope:this.scope,claimAfterSequence:after,claimLimit:limit,referenceOffset,referenceLimit}});
  demand(reply.case==='nativeResidentView'&&sameScope(reply.value.scope,this.scope));const view=validateResidentView(reply.value,this.scope,after,limit,referenceOffset,referenceLimit);
  if(referenceOffset>0)demand(prior&&prior.nextReferenceOffset===referenceOffset&&prior.eligibleReferenceTotal===view.eligibleReferenceTotal&&prior.coordinatorEpoch===view.coordinatorEpoch&&this.residentKnown.length===referenceOffset);
  demand(view.eligibleReferences.every(r=>!this.residentKnown.some(x=>x.referenceId===r.referenceId)));
  // Retain only explicitly browsed native pages; no background library scan.
  this.residentKnown.push(...structuredClone(view.eligibleReferences));this.residentIssued=structuredClone(view);return structuredClone(view);
 }
 async residentOriginalList(view:NativeResidentView,referenceId:string,offset=0,limit=16):Promise<NativeResidentOriginalList>{
  const issued=this.residentIssued;demand(this.canOpenOriginalSource&&issued&&issued.viewId===view.viewId&&this.scope&&sameScope(issued.scope,this.scope)&&!this.pending);
  this.originalIssued=undefined;const proof=originalListRequest(issued,referenceId,offset,limit);
  const r=await this.exchange({case:'nativeResidentOriginalList',value:proof.request});demand(r.case==='nativeResidentOriginalList');const valid=validateOriginalList(r.value,proof.request,proof.unitId,proof.unitRevision);this.originalIssued=structuredClone(valid);return structuredClone(valid);
 }
 async residentOriginalOpen(list:NativeResidentOriginalList,selectionId:string):Promise<NativeResidentOriginalDisplay>{
  const issued=this.originalIssued;demand(this.canOpenOriginalSource&&issued&&list.listId===issued.listId&&this.scope&&sameScope(issued.source?.scope,this.scope)&&issued.choices.some(c=>c.selectionId===selectionId)&&!this.pending);
  this.originalIssued=undefined;const req=create(NativeResidentOriginalOpenRequestSchema,{source:issued.source,listId:issued.listId,selectionId});
  const r=await this.exchange({case:'nativeResidentOriginalOpen',value:req});demand(r.case==='nativeResidentOriginalDisplay');return validateOriginalDisplay(r.value,req,issued,this.configRoot);
 }
 async residentControl(view:NativeResidentView,action:ResidentAction):Promise<NativeResidentControlResult>{
  const issued=this.residentIssued;demand(this.canControlResident&&issued&&view.viewId===issued.viewId&&this.scope&&sameScope(issued.scope,this.scope)&&!this.pending);
  const known=this.residentKnown;const request=residentRequest(issued,action,known);this.residentIssued=undefined;this.residentKnown=[];
  const reply=await this.exchange({case:'nativeResidentControl',value:request},undefined,undefined,undefined,{request,view:issued,known});demand(reply.case==='nativeResidentControlResult');return reply.value;
 }
 async graphView(after=0n,limit=16,revision?:bigint):Promise<NativeGraphView>{
  demand(this.canControlGraph&&this.scope&&!this.pending&&after>=0n&&limit>=0&&limit<=16&&(limit>0||revision!==undefined)&&Number.isInteger(limit)&&(revision===undefined||revision>0n));
  this.graphIssued=undefined;const reply=await this.exchange({case:'nativeGraphView',value:{scope:this.scope,proposalAfter:after,proposalLimit:limit,graphRevision:revision}});demand(reply.case==='nativeGraphView'&&sameScope(reply.value.scope,this.scope));const view=validateGraphView(reply.value,this.scope.projectGeneration,after,limit,revision);this.graphIssued=structuredClone(view);return structuredClone(view);
 }
 async graphControl(view:NativeGraphView,action:GraphAction):Promise<NativeGraphControlResult>{
  const issued=this.graphIssued;demand(this.canControlGraph&&issued&&view.viewId===issued.viewId&&this.scope&&sameScope(issued.scope,this.scope)&&!this.pending);
  const request=graphRequest(issued,action);this.graphIssued=undefined;
  const reply=await this.exchange({case:'nativeGraphControl',value:request},undefined,undefined,{request,view:issued});demand(reply.case==='nativeGraphControlResult');return reply.value;
 }
 /** A held exact terminal-task view is consumed before the reverse
  * review. The caller must not refresh/rebind after the user enters a draft.
  * Receipt is never a new launch or an ordinary ACP prompt. */
 async replaceTask(draft:NativeTaskReplacementDraft):Promise<NativeTaskReplacementResult>{
  const s=this.issued,selected=this.selection;demand(this.canReplaceTask&&s&&this.scope&&selected?.kind==='manual'&&selected.replacementWitness&&!this.pending&&validReplacementDraft(draft));
  const witness=structuredClone(selected.replacementWitness);demand(validReplacementWitness(witness)&&witness.taskId===this.scope.taskId&&witness.revision===this.scope.taskRevision&&witness.role.role===roles[selected.role]);
  const request=create(NativeTaskReplacementRequestSchema,{scope:this.scope,viewId:s.viewId,expectedRevision:s.revision,sessionEpoch:s.sessionEpoch,activeTurn:s.activeTurn,draft:structuredClone(draft)});
  this.issued=undefined;this.profileList=undefined;
  const reply=await this.exchange({case:'nativeTaskReplacement',value:request},undefined,undefined,undefined,undefined,{request,witness});demand(reply.case==='nativeTaskReplacementResult');return reply.value;
 }
 private exchange(method:Method,request?:NativeResearchControlRequest,profile?:NativeResearchProfileChoice,graph?:{request:NativeGraphControlRequest;view:NativeGraphView},resident?:{request:NativeResidentControlRequest;view:NativeResidentView;known:NativeResidentReference[]},replacement?:{request:NativeTaskReplacementRequest;witness:ReplacementWitness}):Promise<Reply>{
  demand(!this.closed&&!this.pending&&this.nextId<=BigInt(Number.MAX_SAFE_INTEGER));const id=this.nextId++;
  return new Promise<Reply>((resolve,reject)=>{this.pending={id,method,resolve,reject,request,profile,graphRequest:graph?.request,graphView:graph?.view,residentRequest:resident?.request,residentView:resident?.view,residentKnown:resident?.known,replacementRequest:replacement?.request,replacementWitness:replacement?.witness,reviewSeen:false,timer:setTimeout(()=>this.fail(),this.timeout)};try{this.write({direction:{case:'applicationRequest',value:{requestId:id,method}}})}catch{this.fail()}}).then(r=>{if(r.case==='error')throw new RpcProblem('Native research request rejected',r.value.code);return r});
 }
 private write(f:MessageInitShape<typeof FrameSchema>){demand(!this.closed&&this.child.stdin.writable);this.child.stdin.write(encode(f),e=>{if(e)this.fail()})}
 private receive(f:Frame){
  const p=this.pending;demand(p&&!this.closed);
  if(f.direction.case==='hostRequest'){
   const h=f.direction.value;
   if(h.method.case==='reviewNativeTaskReplacement'){
    demand(this.replacementEnabled&&this.host.confirmReplacement&&h.requestId===this.lastHost+1n&&p.method.case==='nativeTaskReplacement'&&p.replacementRequest&&p.replacementWitness&&!p.reviewSeen);
    const v=h.method.value;this.lastHost=h.requestId;p.reviewSeen=true;
    demand(uuid(v.reviewId)&&!this.reviews.has(v.reviewId)&&this.reviews.size<8192);
    validateReplacementReview(p.replacementRequest,p.replacementWitness,v);this.reviews.add(v.reviewId);
    p.replacementReview=structuredClone(v);void this.reviewReplacement(p,h.requestId,v);return;
   }
   if(h.method.case==='reviewNativeResidentAction'){
    demand(this.residentEnabled&&this.host.confirmResident&&h.requestId===this.lastHost+1n&&p.method.case==='nativeResidentControl'&&p.residentRequest&&p.residentView&&p.residentKnown&&!p.reviewSeen);
    const v=h.method.value;this.lastHost=h.requestId;p.reviewSeen=true;
    demand(uuid(v.reviewId)&&!this.reviews.has(v.reviewId)&&this.reviews.size<8192&&v.requestSha256===hash(toBinary(NativeResidentControlRequestSchema,p.residentRequest))&&v.reviewSha256===hash(toBinary(ReviewNativeResidentActionSchema,create(ReviewNativeResidentActionSchema,{...v,reviewSha256:''}))));
    this.reviews.add(v.reviewId);validateResidentReview(p.residentView,p.residentRequest,v,p.residentKnown);
    if(v.preview.case==='association'&&v.preview.value.launch)this.validateLaunchDetails(v.preview.value.launch);
    p.residentReview=v;void this.reviewResident(p,h.requestId,v);return;
   }
   if(h.method.case==='reviewNativeGraphAction'){
    demand(this.graphEnabled&&this.host.confirmGraph&&h.requestId===this.lastHost+1n&&p.method.case==='nativeGraphControl'&&p.graphRequest&&p.graphView&&!p.reviewSeen);
    const v=h.method.value;this.lastHost=h.requestId;p.reviewSeen=true;
    demand(uuid(v.reviewId)&&!this.reviews.has(v.reviewId)&&this.reviews.size<8192&&v.requestSha256===hash(toBinary(NativeGraphControlRequestSchema,p.graphRequest))&&v.reviewSha256===hash(toBinary(ReviewNativeGraphActionSchema,create(ReviewNativeGraphActionSchema,{...v,reviewSha256:''}))));
    this.reviews.add(v.reviewId);validateGraphReview(p.graphView,p.graphRequest,v);p.graphReview=v;void this.reviewGraph(p,h.requestId,v);return;
   }
   demand(h.requestId===this.lastHost+1n&&h.method.case==='reviewNativeResearchAction'&&p.method.case==='nativeResearchControl'&&p.request&&!p.reviewSeen);this.lastHost=h.requestId;p.reviewSeen=true;
   const v=h.method.value,req=p.request;demand(uuid(v.reviewId)&&!this.reviews.has(v.reviewId)&&this.reviews.size<8192);this.reviews.add(v.reviewId);
   demand(req.scope&&sameScope(v.scope,req.scope)&&v.viewId===req.viewId&&v.expectedRevision===req.expectedRevision&&v.sessionEpoch===req.sessionEpoch&&v.activeTurn===req.activeTurn&&v.operation===req.operation&&v.requestSha256===hash(toBinary(NativeResearchControlRequestSchema,req))&&v.reviewSha256===hash(toBinary(ReviewNativeResearchActionSchema,create(ReviewNativeResearchActionSchema,{...v,reviewSha256:''}))));
   const start=req.operation===Operation.START,main=req.scope.target===Target.MAIN;
   demand(start?!!v.launch&&v.launch.profileRevision===req.profile?.expectedProfileRevision&&v.launch.profileName===p.profile?.name&&v.projectedText===undefined&&sameWorkflow(v.workflow,req.workflow)&&(main?safe(v.systemPrompt,32*1024,true)&&!!v.systemPrompt.trim()&&v.sourceAttemptId===undefined&&v.priorManualId===undefined&&v.priorManualRevision===undefined:v.systemPrompt===undefined&&canonicalId(v.sourceAttemptId)&&((v.priorManualId===undefined)===(v.priorManualRevision===undefined))&&(v.priorManualId===undefined||canonicalId(v.priorManualId)&&positive(v.priorManualRevision))):!v.launch&&!v.workflow&&v.systemPrompt===undefined&&v.sourceAttemptId===undefined&&v.priorManualId===undefined&&v.priorManualRevision===undefined&&((req.operation===Operation.SEND||req.operation===Operation.RECLAIM)?safe(v.projectedText,req.operation===Operation.SEND?128*1024:1024,true):v.projectedText===undefined));
   void this.review(p,h.requestId,v);return;
  }
  demand(f.direction.case==='applicationResponse');const r=f.direction.value;demand(r.requestId===p.id&&r.result.case!==undefined);if(r.result.case==='nativeResidentControlResult'){demand(p.residentRequest&&p.residentReview&&p.reviewSeen&&p.approved===true);validateResidentOutcome(p.residentRequest,p.residentReview,r.result.value);}if(r.result.case==='nativeGraphControlResult'){demand(p.graphRequest&&p.graphReview&&p.reviewSeen&&p.approved===true);validateGraphOutcome(p.graphRequest,p.graphReview,r.result.value);}if(r.result.case==='nativeTaskReplacementResult'){demand(p.replacementRequest&&p.replacementReview&&p.reviewSeen&&p.approved===true);validateReplacementResult(p.replacementReview,r.result.value);}if(r.result.case==='nativeResearchControlResult')demand(p.request&&p.reviewSeen&&p.approved===true&&r.result.value.applied);
  this.pending=undefined;clearTimeout(p.timer);p.resolve(r.result);
 }
 private async reviewReplacement(p:Pending,id:bigint,v:ReviewNativeTaskReplacement){
  let approved=false;try{approved=await this.host.confirmReplacement?.(Object.freeze(structuredClone(v)))===true}catch{}
  if(this.closed||this.pending!==p)return;p.approved=approved;
  try{this.write({direction:{case:'hostResponse',value:{requestId:id,result:{case:'nativeTaskReplacementDecision',value:{reviewId:v.reviewId,requestSha256:v.requestSha256,reviewSha256:v.reviewSha256,approved}}}}})}catch{this.fail()}
 }
 private async reviewResident(p:Pending,id:bigint,v:ReviewNativeResidentAction){
  let approved=false;try{approved=!!(p.residentView&&await this.host.confirmResident?.(Object.freeze(structuredClone(v)),Object.freeze(structuredClone(p.residentView))))}catch{}
  if(this.closed||this.pending!==p)return;p.approved=approved;
  try{this.write({direction:{case:'hostResponse',value:{requestId:id,result:{case:'nativeResidentActionDecision',value:{reviewId:v.reviewId,requestSha256:v.requestSha256,reviewSha256:v.reviewSha256,approved}}}}})}catch{this.fail()}
 }
 private async reviewGraph(p:Pending,id:bigint,v:ReviewNativeGraphAction){
  let approved=false;try{approved=!!(p.graphView&&await this.host.confirmGraph?.(Object.freeze(structuredClone(v)),Object.freeze(structuredClone(p.graphView))));}catch{}
  if(this.closed||this.pending!==p)return;p.approved=approved;
  try{this.write({direction:{case:'hostResponse',value:{requestId:id,result:{case:'nativeGraphActionDecision',value:{reviewId:v.reviewId,requestSha256:v.requestSha256,reviewSha256:v.reviewSha256,approved}}}}})}catch{this.fail()}
 }
 private validateLaunchDetails(l:NativeIndependentLaunchDetails){demand(safe(l.profileName,256)&&abs(l.program)&&digest(l.executableSha256)&&abs(l.workspace)&&l.workspace===this.projectRoot&&l.workingDirectory===undefined&&l.argv.length<=128&&l.argv.every(a=>safe(a,4096))&&l.environmentRefs.length<=32&&l.environmentRefs.every(n=>safe(n,128)&&/^[A-Za-z0-9_]+$/.test(n))&&safe(l.networkSummary,32*1024,true)&&l.auxiliaryInputs.length<=16&&l.auxiliaryInputs.every(x=>abs(x.path)&&digest(x.sha256))&&l.configChoices.length<=32&&l.configChoices.every(x=>safe(x.id,256)&&(x.value.case==='boolean'||x.value.case==='select'&&safe(x.value.value,256)))&&(l.customPrompt===undefined||safe(l.customPrompt,8192,true))&&!l.osContained&&l.timeoutSeconds>0n&&l.timeoutSeconds<=3600n);}
 private async review(p:Pending,id:bigint,v:ReviewNativeResearchAction){
  let approved=false;try{
   const l=v.launch;
   if(l){
    this.validateLaunchDetails(l);demand(v.systemPrompt===undefined||safe(v.systemPrompt,32*1024,true));
    approved=await this.host.confirmLaunch(Object.freeze(structuredClone(v)))===true;
   }else approved=true; // exact native gesture, already bound to this request
  }catch{}
  if(this.closed||this.pending!==p)return;p.approved=approved;
  try{this.write({direction:{case:'hostResponse',value:{requestId:id,result:{case:'nativeResearchActionDecision',value:{reviewId:v.reviewId,requestSha256:v.requestSha256,reviewSha256:v.reviewSha256,approved}}}}})}catch{this.fail()}
 }
 private fail(){if(this.pending){const p=this.pending;this.pending=undefined;clearTimeout(p.timer);p.reject(new RpcProblem('Native research transport unavailable'))}void this.dispose()}
 dispose(){
  if(this.closing)return this.closing;this.closed=true;this.owner=undefined;this.scope=undefined;this.graphIssued=undefined;this.originalIssued=undefined;this.residentIssued=undefined;this.residentKnown=[];this.issued=undefined;this.profileList=undefined;
  if(this.pending){const p=this.pending;this.pending=undefined;clearTimeout(p.timer);p.reject(new RpcProblem('Native research owner closed'))}
  // EOF asks the daemon to stop and reap all actual workers before
  // releasing its sole writer. A timeout releases only this UI waiter;
  // it cannot kill a live scheduler or imply that it has exited.
  this.child.stdin.end();let timer:ReturnType<typeof setTimeout>|undefined;
  this.closing=Promise.race([this.exited,new Promise<void>(resolve=>{timer=setTimeout(resolve,15000)})]).finally(()=>{if(timer)clearTimeout(timer)});return this.closing;
 }
}
