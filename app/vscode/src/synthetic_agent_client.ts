// Separate, typed application-RPC owner for a fixed synthetic ACP acceptance
// daemon. Never usable with normal library, settings, MCP or model credentials.
import {spawn,type ChildProcessWithoutNullStreams} from 'node:child_process';
import path from 'node:path';
import {lstat,realpath} from 'node:fs/promises';
import {toBinary,type MessageInitShape} from '@bufbuild/protobuf';
import {FrameDecoder,encode,MAX_FRAME,RpcProblem} from './rpc';
import {ApplicationRequestSchema,SyntheticAgentStatusSchema,SyntheticAgentPhase as Phase,SyntheticAgentOperation as Operation,type SyntheticAgentStatus,type SyntheticAgentControlResult,type ApplicationResponse,type Frame} from '../../../crates/litshop-rpc/proto/generated/ts/litshop/application/v1/application_pb';
export {Phase,Operation};
type Method=NonNullable<MessageInitShape<typeof ApplicationRequestSchema>['method']>;
type Reply=ApplicationResponse['result'];
const uuid=(x:unknown):x is string=>typeof x==='string'&&/^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/.test(x);
const check:(ok:unknown)=>asserts ok=(ok)=>{if(!ok)throw new RpcProblem('Invalid or unavailable synthetic ACP scope')};
const text=(v:string,max:number)=>Buffer.byteLength(v,'utf8')<=max&&!/[\u0000-\u0008\u000b\u000c\u000e-\u001f\u007f-\u009f]/u.test(v)&&!/[\uD800-\uDFFF]/u.test(v);
const positive=(v:bigint|undefined)=>v===undefined||v>0n;
export type SyntheticLaunch={executable:string;fixtureRoot:string};
export async function verifySyntheticLaunch(scope:SyntheticLaunch){
 const {executable,fixtureRoot}=scope;
 check(process.platform!=='win32'&&path.isAbsolute(executable)&&path.resolve(executable)===executable&&await realpath(executable)===executable&&(await lstat(executable)).isFile());
 const name=path.basename(fixtureRoot),prefix='litshop-agent-session-fixture-',parent=path.dirname(fixtureRoot);
 check(path.isAbsolute(fixtureRoot)&&path.resolve(fixtureRoot)===fixtureRoot&&name.startsWith(prefix)&&uuid(name.slice(prefix.length))&&await realpath(parent)===parent&&(await lstat(parent)).isDirectory());
 try{await lstat(fixtureRoot);throw new RpcProblem('Synthetic fixture root already exists')}catch(e){if((e as NodeJS.ErrnoException).code!=='ENOENT')throw e;}
 return {executable,fixtureRoot};
}
export function validateSyntheticStatus(s:SyntheticAgentStatus,owner:string,prior?:SyntheticAgentStatus){
 check(s.ownerSession===owner&&uuid(owner)&&uuid(s.viewId)&&uuid(s.projectId)&&s.projectId!==owner&&s.projectGeneration>0n&&uuid(s.profileId)&&s.profileName==='Synthetic ACP peer (not a model)');
 check([Phase.DISCONNECTED,Phase.OPENING,Phase.READY,Phase.RUNNING,Phase.CLOSING,Phase.CLOSED,Phase.FAILED].includes(s.phase)&&s.runtimeRevision>=0n&&positive(s.activeTurn)&&positive(s.completedTurn));
 check((s.conversationId===undefined||uuid(s.conversationId))&&(s.sessionEpoch===undefined||uuid(s.sessionEpoch)&&!!s.conversationId));
 check(!s.canSend||s.phase===Phase.READY&&!!s.sessionEpoch&&!s.archiveFailed&&!s.workerReaped);
 check(!s.canStop||s.phase===Phase.RUNNING&&s.activeTurn!==undefined&&!!s.sessionEpoch&&!s.workerReaped);
 check(s.phase!==Phase.DISCONNECTED||(!s.conversationId&&!s.sessionEpoch&&s.runtimeRevision===0n&&!s.activeTurn&&!s.completedTurn&&!s.history.length&&!s.workerReaped));
 check(!s.workerReaped||(!s.canSend&&!s.canStop&&!s.activeTurn));
 check(s.history.length<=16&&(s.activeUserText===undefined||s.activeTurn!==undefined&&text(s.activeUserText,4096))&&(s.activeAgentText===undefined||s.activeTurn!==undefined&&text(s.activeAgentText,4352)));
 let last=0n;for(const h of s.history){check(h.turn>last&&text(h.userText,4096)&&!!h.userText.trim()&&text(h.agentText,4352)&&text(h.stopReason,64)&&!!h.stopReason);last=h.turn;}
 if(prior){check(prior.projectId===s.projectId&&prior.projectGeneration===s.projectGeneration&&prior.profileId===s.profileId&&prior.profileName===s.profileName&&prior.viewId!==s.viewId&&(!prior.conversationId||prior.conversationId===s.conversationId)&&(!prior.sessionEpoch||prior.sessionEpoch===s.sessionEpoch)&&s.runtimeRevision>=prior.runtimeRevision);}
 return s;
}
/** No arbitrary exchange API, no reverse Host callback, no provider process
 * selection. EOF is the trusted daemon's cancellation/reap lifecycle. */
export class SyntheticAgentApplicationClient{
 private pending?:{id:bigint;resolve:(r:Reply)=>void;reject:(e:Error)=>void;timer:NodeJS.Timeout};
 private serial=1n;private closed=false;private closing?:Promise<void>;private readonly exited:Promise<void>;
 private owner?:string;private issued?:{status:SyntheticAgentStatus;wire:Uint8Array};private prior?:SyntheticAgentStatus;
 private constructor(private readonly child:ChildProcessWithoutNullStreams){
  this.exited=new Promise(resolve=>child.once('close',()=>resolve()));
  const decoder=new FrameDecoder(f=>this.receive(f));
  child.stdout.on('data',(d:Buffer)=>{if(!this.closed)try{decoder.feed(d)}catch{this.fail()}});
  child.stdout.on('end',()=>{if(!this.closed){try{decoder.finish()}catch{}this.fail()}});
  child.stdin.on('error',()=>this.fail());child.on('error',()=>this.fail());child.once('close',()=>{if(!this.closed)this.fail()});child.stderr.resume();
 }
 static async connect(approved:SyntheticLaunch){
  const scope=await verifySyntheticLaunch(approved);
  const child=spawn(scope.executable,['--synthetic-agent-owner','allow','--synthetic-agent-rpc-root',scope.fixtureRoot],{cwd:path.dirname(scope.executable),env:{LANG:'C.UTF-8',LC_ALL:'C.UTF-8'},stdio:['pipe','pipe','pipe'],shell:false,windowsHide:true});
  const c=new SyntheticAgentApplicationClient(child);
  try{
   const r=await c.exchange({case:'initialize',value:{protocolVersion:1,clientName:'litshop-synthetic-agent-host',host:{syntheticAgentOwner:true}}});
   check(r.case==='capabilities');const v=r.value;
   check(v.protocolVersion===1&&!v.nativeResidentOriginalSelection&&!v.nativeResidentVerification&&!v.nativeGraphControl&&!v.nativeOwnerRulesRead&&!v.nativeTaskReplacement&&!v.nativeResearchOwner&&!v.nativeResearchSession&&v.maxFrameBytes===MAX_FRAME&&v.syntheticAgentRuntime&&uuid(v.syntheticAgentSession)&&!v.researchRead&&!v.researchProgress&&!v.researchProgressEvents&&!v.researchCoordinatorProgress&&!v.researchProgressCoordinatorEvents&&!v.researchCoordinatorHistory&&!v.researchTaskHistory&&!v.researchProgressSession&&!v.researchHandoffHistory&&!v.researchEvidence&&!v.researchBoardSignals&&!v.agentRuntimeBridge&&!v.workspaceBridge&&!v.mutation&&!v.ownerSession&&!v.committedEventPoll&&!v.metadataRecovery&&!v.nativeIndependentAgentOwner&&!v.nativeIndependentAgentSession&&!v.nativeIndependentAgentAuth&&!v.agentSettingsOwner&&!v.agentSettingsSession&&!v.inboundMcpOwner&&!v.inboundMcpSession&&!v.eventSubscription);
   c.owner=v.syntheticAgentSession;return c;
  }catch(e){await c.dispose();throw e}
 }
 get ownerSession(){check(this.owner&&!this.closed);return this.owner}
 get isClosed(){return this.closed}
 private receive(f:Frame){check(this.pending&&!this.closed&&f.direction.case==='applicationResponse'&&f.direction.value.requestId===this.pending.id&&f.direction.value.result.case!==undefined);
  const p=this.pending;this.pending=undefined;clearTimeout(p.timer);p.resolve(f.direction.value.result);
 }
 private async exchange(method:Method):Promise<Reply>{
  check(!this.closed&&!this.pending&&this.serial<=BigInt(Number.MAX_SAFE_INTEGER));
  const id=this.serial++;
  const r=await new Promise<Reply>((resolve,reject)=>{
   this.pending={id,resolve,reject,timer:setTimeout(()=>this.fail(),15000)};
   try{this.child.stdin.write(encode({direction:{case:'applicationRequest',value:{requestId:id,method}}}),e=>{if(e)this.fail()})}catch{this.fail()}
  });
  if(r.case==='error')throw new RpcProblem('Synthetic ACP request rejected',r.value.code);return r;
 }
 async status(){
  const owner=this.ownerSession;this.issued=undefined;
  try{const r=await this.exchange({case:'syntheticAgentStatus',value:{ownerSession:owner}});check(r.case==='syntheticAgentStatus');
   const v=validateSyntheticStatus(r.value,owner,this.prior);this.prior=structuredClone(v);this.issued={status:v,wire:toBinary(SyntheticAgentStatusSchema,v)};return v;
  }catch(e){if(!(e instanceof RpcProblem&&e.code!==undefined))await this.dispose();throw e}
 }
 async control(s:SyntheticAgentStatus,operation:Operation,body?:string):Promise<SyntheticAgentControlResult>{
  const owner=this.ownerSession,held=this.issued;check(held&&held.status===s&&Buffer.from(held.wire).equals(Buffer.from(toBinary(SyntheticAgentStatusSchema,s))));
  check(operation===Operation.CONNECT&&s.phase===Phase.DISCONNECTED&&body===undefined||operation===Operation.SEND&&s.canSend&&body!==undefined&&!!body.trim()&&text(body,4096)||operation===Operation.STOP&&s.canStop&&body===undefined||operation===Operation.CLOSE&&!!s.conversationId&&!s.workerReaped&&s.phase!==Phase.CLOSING&&body===undefined);
  this.issued=undefined; // one use, never replay after transport uncertainty
  try{const r=await this.exchange({case:'syntheticAgentControl',value:{ownerSession:owner,viewId:s.viewId,projectId:s.projectId,projectGeneration:s.projectGeneration,conversationId:s.conversationId,sessionEpoch:s.sessionEpoch,runtimeRevision:s.runtimeRevision,activeTurn:s.activeTurn,operation,...(body===undefined?{}:{text:body})}});
   check(r.case==='syntheticAgentControlResult'&&r.value.accepted&&(operation===Operation.SEND?r.value.admittedTurn!==undefined&&r.value.admittedTurn>0n:r.value.admittedTurn===undefined));return r.value;
  }catch(e){if(!(e instanceof RpcProblem&&e.code!==undefined))await this.dispose();throw e}
 }
 private fail(){if(this.pending){const p=this.pending;this.pending=undefined;clearTimeout(p.timer);p.reject(new RpcProblem('Synthetic ACP transport unavailable'))}void this.dispose()}
 dispose(){
  if(this.closing)return this.closing;this.closed=true;this.owner=undefined;this.issued=undefined;
  if(this.pending){const p=this.pending;this.pending=undefined;clearTimeout(p.timer);p.reject(new RpcProblem('Synthetic ACP transport closed'))}
  this.child.stdin.end();
  const term=setTimeout(()=>{if(this.child.exitCode===null&&this.child.signalCode===null)this.child.kill()},12000);
  const kill=setTimeout(()=>{if(this.child.exitCode===null&&this.child.signalCode===null)this.child.kill('SIGKILL')},13500);
  this.closing=this.exited.finally(()=>{clearTimeout(term);clearTimeout(kill)});return this.closing;
 }
}
