// Trusted VS Code extension-host only. The global Rules editor is a separate
// explicitly reviewed native settings connection, never an HTTP/WebView
// writer or an Agent/tool capability. No command/IPC/UI registration here.
import {spawn,type ChildProcessWithoutNullStreams} from 'node:child_process';
import {createHash} from 'node:crypto';
import path from 'node:path';
import {create,fromBinary,toBinary,type MessageInitShape} from '@bufbuild/protobuf';
import {
 ApplicationRequestSchema,FrameSchema,NativeOwnerRuleScopeSchema,NativeOwnerRuleLevel,
 NativeOwnerRulesDigestSchema,NativeOwnerRulesCommitEditSchema,NativeOwnerRulesEditViewSchema,
 ReviewNativeOwnerRulesSchema,NativeReviewCancellationKeySchema,NativeReviewOperationKind,
 NativeOwnerRulesCommitOutcome as Outcome,NativeReviewCancelDisposition as Disposition,
 type Frame,type ApplicationResponse,type NativeOwnerRuleScope,type NativeOwnerRulesEditView,
 type NativeOwnerRulesCommitEdit,type NativeReviewCancellationKey,type ReviewNativeOwnerRules,
 type NativeOwnerRulesCommitResult,type NativeReviewCancelResult,
} from '../../../crates/litshop-rpc/proto/generated/ts/litshop/application/v1/application_pb';
import {canonicalAgentSettingsLaunch,type ReviewedAgentSettingsLaunch} from './agent_settings_native';
import {projectNativeOwnerRules} from './native_owner_rules_model';
import {encode,FrameDecoder,MAX_FRAME,RpcProblem} from './rpc';
import {validOwnerRuleText} from '../../../ui/webview/src/agent-settings-contract';

type Method=NonNullable<MessageInitShape<typeof ApplicationRequestSchema>['method']>;
type Response=ApplicationResponse['result'];
const maxId=BigInt(Number.MAX_SAFE_INTEGER);
const uuid=(s:string)=>/^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/.test(s);
const digest=(b:Uint8Array)=>createHash('sha256').update(b).digest('hex');
const equal=(a:Uint8Array,b:Uint8Array)=>Buffer.from(a).equals(Buffer.from(b));
const sameRules=(a:readonly string[],b:readonly string[])=>a.length===b.length&&a.every((r,i)=>r===b[i]);
const validRules=(v:readonly string[])=>v.length<=8&&v.every(validOwnerRuleText);
const rulesSha=(rules:readonly string[])=>digest(toBinary(NativeOwnerRulesDigestSchema,create(NativeOwnerRulesDigestSchema,{rules:[...rules]})));
const scopeEq=(actual:NativeOwnerRuleScope|undefined,expected:NativeOwnerRuleScope)=>!!actual&&equal(toBinary(NativeOwnerRuleScopeSchema,actual),toBinary(NativeOwnerRuleScopeSchema,expected));
function demand(ok:unknown,message:string):asserts ok{if(!ok)throw new RpcProblem(message)}

export type ReviewedGlobalRulesLaunch=Readonly<ReviewedAgentSettingsLaunch&{roleWrites:false;rulesWrites:true}>;
/** Call only from the native settings host after its explicit owner review of
 * the exact executable/library/configRoot and Rules-write mode. The input is
 * not a WebView action or a reusable browser capability. */
export async function canonicalGlobalRulesLaunch(scope:{executable:string;library:string},configRoot:string):Promise<ReviewedGlobalRulesLaunch>{
 const exact=await canonicalAgentSettingsLaunch(scope,configRoot,false);
 return Object.freeze({...exact,roleWrites:false,rulesWrites:true});
}
export type SavedGlobalRules=Readonly<{level:'global';savedRevision:string;rules:readonly string[]}>;
export type GlobalRulesReview=Readonly<{level:'global';savedRevision:string;previous:readonly string[];next:readonly string[];clearsLayer:boolean;futureLaunchOnly:true}>;
export interface GlobalRulesOwnerHost{
 // signal is invalidated on cancel, EOF, output fault, timeout, or replacement.
 // A late native dialog result is ignored even if it was positive.
 confirmRules(review:GlobalRulesReview,signal:AbortSignal):Promise<boolean>;
}
export type RulesEditReceipt=
 |Readonly<{status:'committed'|'unchanged';revision:string;cancel:'not_requested'|'too_late'|'not_available'|'unconfirmed'}>
 |Readonly<{status:'before_commit';cancelled:boolean;catalogInitializationAttempted:boolean;cancel:'not_requested'|'accepted_before_commit'|'too_late'|'not_available'|'unconfirmed'}>
 |Readonly<{status:'commit_unconfirmed';catalogInitializationAttempted?:boolean;cancel:'not_requested'|'accepted_before_commit'|'too_late'|'not_available'|'unconfirmed'}>
 |Readonly<{status:'committed_binding_unconfirmed';revision:string;cancel:'not_requested'|'too_late'|'not_available'|'unconfirmed'}>
 |Readonly<{status:'not_attempted'}>;
type CommitState={
 request:NativeOwnerRulesCommitEdit;view:NativeOwnerRulesEditView;
 key?:NativeReviewCancellationKey;approval?:boolean;cancelRequested:boolean;
 cancelId?:bigint;cancelResult?:NativeReviewCancelResult;result?:NativeOwnerRulesCommitResult;
 callback:AbortController;signal?:AbortSignal;removeAbort?:()=>void;
};
type Pending={id:bigint;method:Method;timer:NodeJS.Timeout;resolve:(r:Response)=>void;reject:(e:Error)=>void;commit?:CommitState};

function validateExactRulesFrame(frame:Frame,raw:Uint8Array){
 const isReview=frame.direction.case==='hostRequest'&&frame.direction.value.method.case==='reviewNativeOwnerRules';
 const isReceipt=frame.direction.case==='applicationResponse'&&['nativeOwnerRulesView','nativeOwnerRulesEditView','nativeOwnerRulesCommitResult','nativeReviewCancelResult'].includes(frame.direction.value.result.case??'');
 if(isReview||isReceipt){
  // Disallow protobuf duplicate singular/merged fields, unknown nested
  // fields, noncanonical encodings. Older ordinary frames unchanged.
  const canonical=fromBinary(FrameSchema,raw,{readUnknownFields:false});
  demand(equal(toBinary(FrameSchema,canonical),raw),'Noncanonical native Rules response');
 }
}
function keyFromReview(review:ReviewNativeOwnerRules,request:NativeOwnerRulesCommitEdit,view:NativeOwnerRulesEditView,scope:NativeOwnerRuleScope,app:bigint,reverse:bigint):NativeReviewCancellationKey{
 demand(review.request&&review.view&&equal(toBinary(NativeOwnerRulesCommitEditSchema,review.request),toBinary(NativeOwnerRulesCommitEditSchema,request))
  &&equal(toBinary(NativeOwnerRulesEditViewSchema,review.view),toBinary(NativeOwnerRulesEditViewSchema,view))
  &&uuid(review.reviewId)&&review.applicationRequestId===app&&review.reverseRequestId===reverse
  &&review.requestSha256===digest(toBinary(NativeOwnerRulesCommitEditSchema,request))
  &&review.reviewSha256===digest(toBinary(ReviewNativeOwnerRulesSchema,{...review,reviewSha256:''})),'Rules owner review changed');
 return create(NativeReviewCancellationKeySchema,{ownerSession:scope.ownerSession,operationKind:NativeReviewOperationKind.OWNER_RULES_EDIT,
  applicationRequestId:app,reverseRequestId:reverse,reviewId:review.reviewId,requestSha256:review.requestSha256,
  reviewSha256:review.reviewSha256,editViewId:view.editViewId});
}
const keyEq=(a:NativeReviewCancellationKey|undefined,b:NativeReviewCancellationKey|undefined)=>!!a&&!!b&&equal(toBinary(NativeReviewCancellationKeySchema,a),toBinary(NativeReviewCancellationKeySchema,b));
function validateResult(r:NativeOwnerRulesCommitResult,c:CommitState,scope:NativeOwnerRuleScope){
 demand(scopeEq(r.scope,scope)&&keyEq(r.key,c.key),'Unbound native Rules commit receipt');
 const changed=!sameRules(c.view.oldRules,c.request.nextRules);
 const old=c.view.savedRevision;
 switch(r.outcome){
  case Outcome.COMMITTED:
  case Outcome.UNCHANGED:
  case Outcome.COMMITTED_BINDING_UNCONFIRMED:
   demand(c.approval===true&&r.cancelled===undefined&&r.catalogInitializationAttempted===undefined&&r.revision!==undefined
    &&r.revision<=maxId&&(r.outcome===Outcome.UNCHANGED?!changed&&r.revision===old:changed&&r.revision===old+1n),'Unverified native Rules revision');
   return;
  case Outcome.BEFORE_COMMIT:
   demand(r.revision===undefined&&typeof r.cancelled==='boolean'&&typeof r.catalogInitializationAttempted==='boolean','Unverified precommit receipt');return;
  case Outcome.COMMIT_UNCONFIRMED:
   demand(c.approval===true&&r.revision===undefined&&r.cancelled===undefined&&typeof r.catalogInitializationAttempted==='boolean','Unverified unknown commit receipt');return;
  default:throw new RpcProblem('Unknown native Rules commit outcome');
 }
}
function receipt(c:CommitState):RulesEditReceipt{
 const r=c.result;
 const cancel=c.cancelId===undefined?(c.cancelRequested?'unconfirmed':'not_requested'):c.cancelResult?.disposition===Disposition.ACCEPTED_BEFORE_COMMIT?'accepted_before_commit':
  c.cancelResult?.disposition===Disposition.TOO_LATE?'too_late':c.cancelResult?.disposition===Disposition.NOT_AVAILABLE?'not_available':'unconfirmed';
 if(!r)return {status:'commit_unconfirmed',cancel};
 if(cancel==='accepted_before_commit')demand(r.outcome===Outcome.BEFORE_COMMIT&&r.cancelled===true,'Conflicting native Rules receipts');
 switch(r.outcome){
  case Outcome.COMMITTED:
  case Outcome.UNCHANGED:
   // The durable result is independent from cancellation. A missing cancel
   // acknowledgement is a transport uncertainty, not a second write.
   return {status:r.outcome===Outcome.COMMITTED?'committed':'unchanged',revision:r.revision!.toString(),cancel:cancel as 'not_requested'|'too_late'|'not_available'|'unconfirmed'};
  case Outcome.COMMITTED_BINDING_UNCONFIRMED:return {status:'committed_binding_unconfirmed',revision:r.revision!.toString(),cancel:cancel as 'not_requested'|'too_late'|'not_available'|'unconfirmed'};
  case Outcome.BEFORE_COMMIT:
   return {status:'before_commit',cancelled:r.cancelled!,catalogInitializationAttempted:r.catalogInitializationAttempted!,cancel};
  case Outcome.COMMIT_UNCONFIRMED:return {status:'commit_unconfirmed',catalogInitializationAttempted:r.catalogInitializationAttempted,cancel};
  default:return {status:'commit_unconfirmed',cancel};
 }
}

/** Serial native settings Rules lane: original app request and optional one
 * exact cancel request are separately correlated. The existing read-only
 * native settings client is not silently upgraded. No retry or automatic
 * reconnect. On uncertain receipt the caller must explicitly reread. */
export class NativeGlobalRulesAuthoringClient{
 private next=1n;private lastHost=0n;private current?:Pending;private held?:SavedGlobalRules;
 private scope?:NativeOwnerRuleScope;private busy=false;private ending=false;private dead=false;
 private readonly exited:Promise<void>;
 private constructor(private readonly child:ChildProcessWithoutNullStreams,private readonly owner:GlobalRulesOwnerHost,private readonly deadlineMs:number){
  this.exited=new Promise(resolve=>child.once('close',()=>resolve()));
  const decoder=new FrameDecoder(frame=>this.receive(frame),validateExactRulesFrame,true);
  child.stdout.on('data',(chunk:Buffer)=>{if(!this.dead)try{decoder.feed(chunk)}catch{this.fail('Invalid native Rules frame')}});
  child.stdout.once('end',()=>{try{decoder.finish()}catch{}this.fail('Native Rules output closed')});
  child.stderr.resume();child.once('error',()=>this.fail('Native Rules process unavailable'));
  child.stdin.on('error',()=>this.fail('Native Rules input closed'));
  child.once('close',()=>this.fail('Native Rules process exited'));
 }
 static async connect(approved:ReviewedGlobalRulesLaunch,owner:GlobalRulesOwnerHost,signal?:AbortSignal,deadlineMs=150000){
  demand(approved.roleWrites===false&&approved.rulesWrites===true&&typeof owner.confirmRules==='function'&&Number.isInteger(deadlineMs)&&deadlineMs>=100&&deadlineMs<=180000&&!signal?.aborted,'Native Rules startup not reviewed');
  const exact=await canonicalGlobalRulesLaunch(approved,approved.configRoot);
  demand(exact.executable===approved.executable&&exact.library===approved.library&&exact.configRoot===approved.configRoot&&!signal?.aborted,'Reviewed native Rules startup changed');
  const env:NodeJS.ProcessEnv={};
  for(const key of ['SystemRoot','WINDIR','TEMP','TMP','LANG','LC_ALL'])if(process.env[key]!==undefined)env[key]=process.env[key];
  const child=spawn(exact.executable,['--library',exact.library,'--agent-settings-root',exact.configRoot,'--native-owner-rules-writes','allow'],
   {cwd:path.dirname(exact.executable),env,stdio:['pipe','pipe','pipe'],shell:false,windowsHide:true});
  const c=new NativeGlobalRulesAuthoringClient(child,owner,deadlineMs);
  const abort=()=>void c.dispose();signal?.addEventListener('abort',abort,{once:true});
  try{
   const r=await c.exchange({case:'initialize',value:{protocolVersion:1,clientName:'litshop-vscode-native-rules',host:{
    agentSettingsOwner:true,nativeOwnerRulesRead:true,nativeOwnerRulesReview:true,nativeReviewCancellation:true}}});
   demand(r.case==='capabilities','Native Rules capability absent');
   const v=r.value;
   demand(v.protocolVersion===1&&v.maxFrameBytes===MAX_FRAME&&v.maxPage===64&&v.libraryRead&&v.agentSettingsOwner&&uuid(v.agentSettingsSession)
    &&v.nativeOwnerRulesRead&&v.nativeOwnerRulesWrite&&v.nativeReviewCancellation&&!v.agentRoleReview
    &&!v.researchRead&&!v.mutation&&!v.eventSubscription&&!v.workspaceBridge&&!v.agentRuntimeBridge&&!v.ownerSession&&!v.committedEventPoll&&!v.metadataRecovery
    &&!v.researchProgress&&!v.researchProgressSession&&!v.researchProgressEvents&&!v.researchCoordinatorHistory&&!v.researchCoordinatorProgress&&!v.researchTaskHistory&&!v.researchHandoffHistory&&!v.researchEvidence&&!v.researchBoardSignals&&!v.researchProgressCoordinatorEvents
    &&!v.inboundMcpOwner&&!v.inboundMcpSession&&!v.syntheticAgentRuntime&&!v.syntheticAgentSession&&!v.researchArchiveOwner&&!v.researchArchiveSession
    &&!v.independentChatRead&&!v.independentChatCreate&&!v.independentChatSession&&!v.independentAgentRuntime&&!v.independentAgentSession
    &&!v.nativeIndependentAgentOwner&&!v.nativeIndependentAgentSession&&!v.nativeIndependentAgentAuth&&!v.nativeResearchOwner&&!v.nativeResearchSession
    &&!v.nativeGraphControl&&!v.nativeResidentVerification&&!v.nativeResidentOriginalSelection&&!v.nativeTaskReplacement&&!signal?.aborted,'Native Rules capability differs from reviewed startup');
   c.scope=create(NativeOwnerRuleScopeSchema,{ownerSession:v.agentSettingsSession,level:NativeOwnerRuleLevel.GLOBAL});return c;
  }catch(e){await c.dispose();throw e}finally{signal?.removeEventListener('abort',abort)}
 }
 get isClosed(){return this.ending||this.dead}
 private id(){demand(this.next<=maxId,'Native Rules request IDs exhausted');return this.next++}
 private write(frame:MessageInitShape<typeof FrameSchema>){
  demand(!this.isClosed&&this.child.stdin.writable,'Native Rules input closed');
  this.child.stdin.write(encode(frame),err=>{if(err)this.fail('Native Rules input write failed')});
 }
 private exchange(method:Method,commit?:CommitState):Promise<Response>{
  demand(!this.isClosed&&!this.current,'Native Rules connection closed or busy');
  const id=this.id();
  return new Promise<Response>((resolve,reject)=>{
   const p:Pending={id,method,commit,resolve,reject,timer:setTimeout(()=>this.fail('Native Rules deadline exceeded'),this.deadlineMs)};
   this.current=p;
   if(commit&&commit.signal){
    const signal=commit.signal;
    const cancel=()=>this.cancel(p);
    signal.addEventListener('abort',cancel,{once:true});commit.removeAbort=()=>signal.removeEventListener('abort',cancel);
    if(signal.aborted)commit.cancelRequested=true;
   }
   try{this.write({direction:{case:'applicationRequest',value:{requestId:id,method}}})}catch{this.fail('Native Rules request unavailable')}
  });
 }
 async read():Promise<SavedGlobalRules>{
  demand(!this.isClosed&&!this.busy&&this.scope,'Native Rules connection closed or busy');this.busy=true;this.held=undefined;
  try{
   const scope=this.scope;
   const r=await this.exchange({case:'nativeOwnerRulesRead',value:{scope}});
   demand(!this.isClosed&&this.scope===scope&&r.case==='nativeOwnerRulesView','Expected exact current saved Rules');
   const v=projectNativeOwnerRules(this.scope,r.value);
   demand(v.level==='global'&&r.value.savedRevision<=maxId,'Invalid global Rules revision');
   const saved=Object.freeze({level:'global' as const,savedRevision:v.savedRevision,rules:Object.freeze([...v.rules])});
   this.held=saved;return saved;
  }catch(e){void this.dispose();throw e}finally{this.busy=false}
 }
 async edit(saved:SavedGlobalRules,next:readonly string[],signal?:AbortSignal):Promise<RulesEditReceipt>{
  demand(!this.isClosed&&!this.busy&&this.scope&&this.held===saved&&validRules(next),'Stale or unavailable native Rules edit');
  this.busy=true;this.held=undefined;
  const scope=this.scope,draft=[...next],rev=BigInt(saved.savedRevision),oldSha=rulesSha(saved.rules);
  let c:CommitState|undefined;
  try{
   if(signal?.aborted)return {status:'not_attempted'};
   const r=await this.exchange({case:'nativeOwnerRulesOpenEdit',value:{scope,savedRevision:rev,oldRulesSha256:oldSha}});
   if(r.case==='error')return {status:'not_attempted'};
   demand(r.case==='nativeOwnerRulesEditView','Expected native Rules edit view');
   const v=r.value;
   demand(scopeEq(v.scope,scope)&&v.savedRevision===rev&&uuid(v.editViewId)&&v.oldRulesSha256===oldSha&&sameRules(v.oldRules,saved.rules)&&rulesSha(v.oldRules)===oldSha,'Native Rules edit view changed');
   if(signal?.aborted||this.isClosed)return {status:'not_attempted'};
   const request=create(NativeOwnerRulesCommitEditSchema,{scope,editViewId:v.editViewId,savedRevision:rev,oldRulesSha256:oldSha,nextRules:draft});
   c={request,view:v,cancelRequested:false,callback:new AbortController(),signal};
   const result=await this.exchange({case:'nativeOwnerRulesCommitEdit',value:request},c);
   if(result.case==='error'&&!c.key)return {status:'not_attempted'};
   demand(result.case==='nativeOwnerRulesCommitResult'&&c.result,'Native Rules commit receipt missing');
   const actual=receipt(c);
   if(actual.status==='commit_unconfirmed'||actual.status==='committed_binding_unconfirmed')void this.dispose();
   return actual;
  }catch{
   // Once CommitEdit has been issued, never equate lost output, timeout or
   // disconnect with rollback. Do not automatically replay or reopen.
   void this.dispose();
   if(c){
    // A previously checked original receipt remains valid even if its
    // separate cancel acknowledgement was lost. Contradictory receipts
    // instead fail closed without guessing a current revision.
    try{if(c.result)return receipt(c)}catch{}
    return {status:'commit_unconfirmed',cancel:c.cancelRequested?'unconfirmed':'not_requested'};
   }
   return {status:'not_attempted'};
  }finally{c?.removeAbort?.();c?.callback.abort();this.busy=false}
 }
 private cancel(p:Pending){
  const c=p.commit;
  if(this.current!==p||!c)return;
  c.cancelRequested=true;c.callback.abort();
  // Before exact reverse identity exists, wait without approving. On panel
  // disposal EOF cancels the real token. One exact cancellation per review.
  if(!c.key||c.cancelId!==undefined||this.isClosed)return;
  try{
   c.cancelId=this.id();this.write({direction:{case:'applicationRequest',value:{requestId:c.cancelId,method:{case:'cancelNativeReview',value:{key:c.key}}}}});
  }catch{this.fail('Native Rules cancellation delivery unconfirmed')}
 }
 private async review(p:Pending){
  const c=p.commit!;let approved=false;
  try{
   demand(c.key&&!this.isClosed&&!c.cancelRequested,'Native Rules review retired');
   approved=await this.owner.confirmRules(Object.freeze({level:'global',savedRevision:c.view.savedRevision.toString(),
    previous:Object.freeze([...c.view.oldRules]),next:Object.freeze([...c.request.nextRules]),clearsLayer:c.request.nextRules.length===0,futureLaunchOnly:true}),c.callback.signal)===true;
  }catch{}
  if(this.current!==p||this.isClosed||c.cancelRequested||c.callback.signal.aborted)return;
  c.approval=approved;
  try{this.write({direction:{case:'hostResponse',value:{requestId:c.key!.reverseRequestId,result:{case:'nativeOwnerRulesDecision',value:{key:c.key,approved}}}}})}
  catch{this.fail('Native Rules decision delivery unconfirmed')}
 }
 private finish(p:Pending,response:Response){
  demand(this.current===p,'Native Rules pending request changed');
  this.current=undefined;clearTimeout(p.timer);p.commit?.removeAbort?.();p.commit?.callback.abort();p.resolve(response);
 }
 private receive(frame:Frame){
  const p=this.current;demand(p&&!this.dead,'Unsolicited native Rules response');
  const c=p.commit;
  if(frame.direction.case==='hostRequest'){
   const h=frame.direction.value;
   demand(c&&this.scope&&!c.key&&!c.result&&h.requestId===this.lastHost+1n&&h.requestId<=maxId&&h.method.case==='reviewNativeOwnerRules','Unexpected native Rules review');
   c.key=keyFromReview(h.method.value,c.request,c.view,this.scope,p.id,h.requestId);this.lastHost=h.requestId;
   if(c.cancelRequested)this.cancel(p);else if(!this.isClosed)void this.review(p);
   return;
  }
  demand(frame.direction.case==='applicationResponse','Unexpected native Rules direction');
  const response=frame.direction.value,r=response.result;
  demand(r.case!==undefined,'Missing native Rules response');
  if(c?.cancelId!==undefined&&response.requestId===c.cancelId){
   demand(c.result&&!c.cancelResult&&r.case==='nativeReviewCancelResult'&&keyEq(r.value.key,c.key)
     &&[Disposition.ACCEPTED_BEFORE_COMMIT,Disposition.TOO_LATE,Disposition.NOT_AVAILABLE].includes(r.value.disposition),'Unbound native Rules cancel receipt');
   c.cancelResult=r.value;receipt(c);
   this.finish(p,{case:'nativeOwnerRulesCommitResult',value:c.result});return;
  }
  demand(response.requestId===p.id,'Native Rules response identity changed');
  if(c){
   if(r.case==='error'){demand(!c.key&&!c.cancelId,'Native Rules outcome unconfirmed');this.finish(p,r);return}
   demand(this.scope&&r.case==='nativeOwnerRulesCommitResult'&&!c.result,'Native Rules commit outcome missing');
   validateResult(r.value,c,this.scope);c.result=r.value;c.callback.abort();
   if(c.cancelId===undefined)this.finish(p,r);return;
  }
  this.finish(p,r);
 }
 private fail(message:string){
  if(this.dead)return;this.dead=true;
  const p=this.current;this.current=undefined;
  if(p){clearTimeout(p.timer);p.commit?.removeAbort?.();p.commit?.callback.abort();p.reject(new RpcProblem(message))}
  void this.dispose();
 }
 dispose():Promise<void>{
  if(!this.ending){
   this.ending=true;this.held=undefined;this.current?.commit?.callback.abort();
   // Dedicated Global lane has no running Agent. End ingress to trigger the
   // real server cancel gate, keep draining stdout until child exits. No
   // immediate force-kill while an SQLite outcome may be unknown.
   this.child.stdin.end();
  }
  return this.exited;
 }
}
