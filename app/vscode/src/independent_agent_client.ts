// Separate, typed application-RPC owner for a fixed standalone fixture ACP acceptance
// daemon. Never usable with normal library, settings, MCP or model credentials.
import {spawn,type ChildProcessWithoutNullStreams} from 'node:child_process';
import path from 'node:path';
import {randomUUID} from 'node:crypto';
import type {IndependentChatHistory as BrowserHistory} from '../../../ui/webview/src/browser-host';
import {decodeIndependentHistory} from '../../../ui/webview/src/browser-host';
import type {IndependentFixtureView,IndependentFixtureControl} from '../../../ui/webview/src/independent-agent-contract';
import {lstat,realpath} from 'node:fs/promises';
import {toBinary,type MessageInitShape} from '@bufbuild/protobuf';
import {FrameDecoder,encode,MAX_FRAME,RpcProblem} from './rpc';
import {ApplicationRequestSchema,IndependentAgentStatusSchema,IndependentAgentPhase as Phase,IndependentAgentOperation as Operation,IndependentAgentOutcome as Outcome,IndependentWorkspaceState,type IndependentAgentStatus,type IndependentAgentControlResult,type IndependentChatSummary,type IndependentChatCursor,type ApplicationResponse,type Frame} from '../../../crates/litshop-rpc/proto/generated/ts/litshop/application/v1/application_pb';
export {Phase,Operation};
type Method=NonNullable<MessageInitShape<typeof ApplicationRequestSchema>['method']>;
type Reply=ApplicationResponse['result'];
const uuid=(x:unknown):x is string=>typeof x==='string'&&/^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/.test(x);
const check:(ok:unknown)=>asserts ok=(ok)=>{if(!ok)throw new RpcProblem('Invalid or unavailable standalone fixture ACP scope')};
const text=(v:string,max:number)=>Buffer.byteLength(v,'utf8')<=max&&!/[\u0000-\u0008\u000b\u000c\u000e-\u001f\u007f-\u009f]/u.test(v)&&!/[\uD800-\uDFFF]/u.test(v);
const positive=(v:bigint|undefined)=>v===undefined||v>0n;
export type IndependentFixtureLaunch={executable:string;fixtureRoot:string};
export async function verifyIndependentFixtureLaunch(scope:IndependentFixtureLaunch){
 const {executable,fixtureRoot}=scope;
 check(process.platform!=='win32'&&path.isAbsolute(executable)&&path.resolve(executable)===executable&&await realpath(executable)===executable&&(await lstat(executable)).isFile());
 const name=path.basename(fixtureRoot),prefix='litshop-independent-agent-fixture-',parent=path.dirname(fixtureRoot);
 check(path.isAbsolute(fixtureRoot)&&path.resolve(fixtureRoot)===fixtureRoot&&name.startsWith(prefix)&&uuid(name.slice(prefix.length))&&await realpath(parent)===parent&&(await lstat(parent)).isDirectory());
 try{await lstat(fixtureRoot);throw new RpcProblem('Standalone fixture root already exists')}catch(e){if((e as NodeJS.ErrnoException).code!=='ENOENT')throw e;}
 return {executable,fixtureRoot};
}
export class IndependentAgentApplicationClient{
 private pending?:{id:bigint;resolve:(r:Reply)=>void;reject:(e:Error)=>void;timer:NodeJS.Timeout};
 private serial=1n;private closed=false;private closing?:Promise<void>;private readonly exited:Promise<void>;
 private owner?:string;private catalog?:string;private chat?:string;private issued?:{status:IndependentAgentStatus;wire:Uint8Array};private prior?:IndependentAgentStatus;private historyCache?:{revision:bigint;pages:BrowserHistory[]};
 private constructor(private readonly child:ChildProcessWithoutNullStreams){
  this.exited=new Promise(resolve=>child.once('close',()=>resolve()));
  const decoder=new FrameDecoder(f=>this.receive(f));
  child.stdout.on('data',(d:Buffer)=>{if(!this.closed)try{decoder.feed(d)}catch{this.fail()}});
  child.stdout.on('end',()=>{if(!this.closed){try{decoder.finish()}catch{}this.fail()}});
  child.stdin.on('error',()=>this.fail());child.on('error',()=>this.fail());child.once('close',()=>{if(!this.closed)this.fail()});child.stderr.resume();
 }
 static async connect(approved:IndependentFixtureLaunch){
  const scope=await verifyIndependentFixtureLaunch(approved);
  const child=spawn(scope.executable,['--independent-agent-owner','allow','--independent-agent-rpc-root',scope.fixtureRoot],{cwd:path.dirname(scope.executable),env:{LANG:'C.UTF-8',LC_ALL:'C.UTF-8'},stdio:['pipe','pipe','pipe'],shell:false,windowsHide:true});
  const c=new IndependentAgentApplicationClient(child);
  try{
   const r=await c.exchange({case:'initialize',value:{protocolVersion:1,clientName:'litshop-standalone-fixture-host',host:{independentChatOwner:true,independentAgentOwner:true}}});
   check(r.case==='capabilities');const v=r.value;
   check(v.protocolVersion===1&&!v.nativeResidentOriginalSelection&&!v.nativeResidentVerification&&!v.nativeGraphControl&&!v.nativeOwnerRulesRead&&!v.nativeTaskReplacement&&!v.nativeResearchOwner&&!v.nativeResearchSession&&v.maxFrameBytes===MAX_FRAME&&v.independentChatRead&&v.independentChatCreate&&v.independentAgentRuntime&&uuid(v.independentChatSession)&&uuid(v.independentAgentSession)&&v.independentChatSession!==v.independentAgentSession&&!v.researchRead&&!v.researchHandoffHistory&&!v.researchEvidence&&!v.researchBoardSignals&&!v.researchProgress&&!v.syntheticAgentRuntime&&!v.agentRuntimeBridge&&!v.workspaceBridge&&!v.mutation&&!v.ownerSession&&!v.committedEventPoll&&!v.metadataRecovery&&!v.nativeIndependentAgentOwner&&!v.nativeIndependentAgentSession&&!v.nativeIndependentAgentAuth&&!v.agentSettingsOwner&&!v.agentSettingsSession&&!v.inboundMcpOwner&&!v.inboundMcpSession&&!v.researchArchiveOwner&&!v.eventSubscription);
   c.owner=v.independentAgentSession;c.catalog=v.independentChatSession;c.chat=randomUUID();
   const created=await c.exchange({case:'createIndependentChat',value:{ownerSession:c.catalog,chatId:c.chat}});
   check(created.case==='independentChatCreated'&&created.value.chatId===c.chat&&created.value.messageCount===0&&created.value.revision>0n&&created.value.workspaceState===IndependentWorkspaceState.READY);
   return c;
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
  if(r.case==='error')throw new RpcProblem('Standalone fixture ACP request rejected',r.value.code);return r;
 }
 private validate(s:IndependentAgentStatus){
  const prior=this.prior;
  check(s.ownerSession===this.ownerSession&&s.chatId===this.chat&&uuid(s.viewId)&&s.catalogRevision>0n&&s.messageCount<=8192&&[Phase.DISCONNECTED,Phase.OPENING,Phase.READY,Phase.RUNNING,Phase.CLOSING,Phase.CLOSED,Phase.FAILED].includes(s.phase)&&[Outcome.UNSPECIFIED,Outcome.COMPLETED,Outcome.CANCELLED,Outcome.INTERRUPTED,Outcome.FAILED,Outcome.CANCELLED_BEFORE_DISPATCH].includes(s.lastOutcome));
  check(s.sessionEpoch===undefined||uuid(s.sessionEpoch));check(positive(s.activeTurn));
  check(s.activeAgentText===undefined||s.activeTurn!==undefined&&text(s.activeAgentText,4352));
  check(!s.canStart||s.workerReaped&&!s.archiveFailed);
  check(!s.canSend||s.phase===Phase.READY&&!!s.sessionEpoch&&!s.archiveFailed&&!s.workerReaped);
  check(!s.canStop||s.phase===Phase.RUNNING&&s.activeTurn!==undefined&&!!s.activeAgentText&&!s.workerReaped);
  check(!s.canClose||!!s.sessionEpoch&&!s.workerReaped&&![Phase.CLOSING,Phase.CLOSED,Phase.FAILED].includes(s.phase));
  check(!s.workerReaped||!s.activeTurn&&!s.canSend&&!s.canStop&&!s.canClose);
  if(prior){check(s.viewId!==prior.viewId&&s.catalogRevision>=prior.catalogRevision&&s.messageCount>=prior.messageCount);if(prior.sessionEpoch&&prior.sessionEpoch!==s.sessionEpoch)check(prior.workerReaped&&!!s.sessionEpoch);}
 }
 private async history(s:IndependentAgentStatus):Promise<BrowserHistory[]>{
  if(this.historyCache?.revision===s.catalogRevision)return this.historyCache.pages;
  const r=await this.exchange({case:'listIndependentChats',value:{ownerSession:this.catalog!,limit:32}});
  check(r.case==='independentChatPage'&&r.value.chats.length===1&&!r.value.nextBefore);
  const row:IndependentChatSummary=r.value.chats[0];check(row.chatId===s.chatId&&row.revision===s.catalogRevision&&row.messageCount===s.messageCount&&row.workspaceState===IndependentWorkspaceState.READY);
  const summary={id:row.chatId,title:row.title,revision:row.revision.toString(),messageCount:row.messageCount,workspaceReady:true};
  let cursor:Pick<IndependentChatCursor,'messageIndex'|'byteOffset'>|undefined=undefined,total=0;
  const pages:BrowserHistory[]=[];
  do{
   const resp=await this.exchange({case:'readIndependentChat',value:{ownerSession:this.catalog!,chatId:s.chatId,expectedRevision:s.catalogRevision,cursor,limit:32}});
   check(resp.case==='independentChatHistory');const p=resp.value;
   check(p.summary?.chatId===row.chatId&&p.summary.revision===row.revision&&p.summary.messageCount===row.messageCount&&p.summary.title===row.title&&p.summary.workspaceState===row.workspaceState);
   const page=decodeIndependentHistory({summary,chunks:p.chunks.map(c=>({messageIndex:c.messageIndex,byteOffset:c.byteOffset,human:c.human,text:c.text,messageComplete:c.messageComplete})),...(p.next?{next:{messageIndex:p.next.messageIndex,byteOffset:p.next.byteOffset}}:{})},summary,cursor??{messageIndex:0,byteOffset:0});
   for(const c of page.chunks)total+=Buffer.byteLength(c.text);check(total<=2*1024*1024&&pages.length<256);
   pages.push(page);cursor=page.next;
  }while(cursor);
  this.historyCache={revision:s.catalogRevision,pages};return pages;
 }
 async status():Promise<IndependentFixtureView>{
  this.issued=undefined;
  try{const r=await this.exchange({case:'independentAgentStatus',value:{ownerSession:this.ownerSession,chatId:this.chat!}});check(r.case==='independentAgentStatus');const s=r.value;this.validate(s);
   const history=await this.history(s);this.prior=structuredClone(s);this.issued={status:s,wire:toBinary(IndependentAgentStatusSchema,s)};
   return {viewId:s.viewId,phase:Phase[s.phase].toLowerCase() as IndependentFixtureView['phase'],outcome:Outcome[s.lastOutcome].toLowerCase() as IndependentFixtureView['outcome'],canStart:s.canStart,canSend:s.canSend,canStop:s.canStop,canClose:s.canClose,archiveFailed:s.archiveFailed,workerReaped:s.workerReaped,activeText:s.activeAgentText,history,epoch:s.sessionEpoch};
  }catch(e){if(!(e instanceof RpcProblem&&e.code!==undefined))await this.dispose();throw e}
 }
 async control(c:IndependentFixtureControl):Promise<IndependentAgentControlResult>{
  const held=this.issued;if(!held||held.status.viewId!==c.viewId||!Buffer.from(held.wire).equals(Buffer.from(toBinary(IndependentAgentStatusSchema,held.status))))throw new RpcProblem("Standalone fixture selection changed",-32131);
  const s=held.status,op={start:Operation.START,send:Operation.SEND,stop:Operation.STOP,close:Operation.CLOSE}[c.operation];
  this.issued=undefined;
  const r=await this.exchange({case:'independentAgentControl',value:{ownerSession:this.ownerSession,viewId:s.viewId,chatId:s.chatId,expectedCatalogRevision:s.catalogRevision,sessionEpoch:s.sessionEpoch,activeTurn:s.activeTurn,operation:op,...(c.operation==='send'?{text:c.text}:{})}});
  try{check(r.case==='independentAgentControlResult'&&r.value.accepted&&(op===Operation.SEND?r.value.admittedTurn!==undefined&&r.value.admittedTurn>0n:r.value.admittedTurn===undefined));return r.value;}catch(e){await this.dispose();throw e;}
 }
 private fail(){if(this.pending){const p=this.pending;this.pending=undefined;clearTimeout(p.timer);p.reject(new RpcProblem('Standalone fixture ACP transport unavailable'))}void this.dispose()}
 dispose(){
  if(this.closing)return this.closing;this.closed=true;this.owner=undefined;this.catalog=undefined;this.chat=undefined;this.issued=undefined;
  if(this.pending){const p=this.pending;this.pending=undefined;clearTimeout(p.timer);p.reject(new RpcProblem('Standalone fixture ACP transport closed'))}
  this.child.stdin.end();
  const term=setTimeout(()=>{if(this.child.exitCode===null&&this.child.signalCode===null)this.child.kill()},12000);
  const kill=setTimeout(()=>{if(this.child.exitCode===null&&this.child.signalCode===null)this.child.kill('SIGKILL')},13500);
  this.closing=this.exited.finally(()=>{clearTimeout(term);clearTimeout(kill)});return this.closing;
 }
}
