// Dedicated trusted-host stdio reader. Browser/WebView never sees the private
// owner session, catalog root, chat IDs, file locators or a generic RPC port.
import {spawn,type ChildProcessWithoutNullStreams} from 'node:child_process';
import path from 'node:path';
import type {MessageInitShape} from '@bufbuild/protobuf';
import {canonicalNativeIndependentLaunch,type NativeIndependentLaunch} from './native_independent_agent';
import {FrameDecoder,encode,MAX_FRAME,RpcProblem} from './rpc';
import {ApplicationRequestSchema,QuickAssistantArchiveOutcome as Outcome,type ApplicationResponse,type Frame,type QuickAssistantArchiveSummary,type QuickAssistantArchiveHistory,type IndependentChatCursor} from '../../../crates/litshop-rpc/proto/generated/ts/litshop/application/v1/application_pb';
type Method=NonNullable<MessageInitShape<typeof ApplicationRequestSchema>['method']>;
type Reply=ApplicationResponse['result'];
const demand:(ok:unknown)=>asserts ok=ok=>{if(!ok)throw new RpcProblem('Quick Assistant archive unavailable or changed');};
const uuid=(v:unknown):v is string=>typeof v==='string'&&/^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/.test(v);
const text=(s:unknown,max:number):s is string=>typeof s==='string'&&Buffer.byteLength(s)<=max&&!/[\u0000-\u0008\u000b\u000c\u000e-\u001f\u007f-\u009f]|[\uD800-\uDFFF]/u.test(s);
const same=(a:QuickAssistantArchiveSummary|undefined,b:QuickAssistantArchiveSummary)=>!!a&&a.chatId===b.chatId&&a.revision===b.revision&&a.title===b.title&&a.messageCount===b.messageCount&&a.outcome===b.outcome;
const outcome=(x:Outcome)=>[Outcome.COMPLETED,Outcome.CANCELLED,Outcome.INTERRUPTED,Outcome.FAILED,Outcome.CLOSED].includes(x);
const validRow=(r:QuickAssistantArchiveSummary)=>uuid(r.chatId)&&r.revision>0n&&text(r.title,4096)&&Number.isSafeInteger(r.messageCount)&&r.messageCount>=0&&outcome(r.outcome);
const cursorMatches=(a:IndependentChatCursor|undefined,index:number,offset:number)=>!!a&&a.messageIndex===index&&a.byteOffset===offset;
interface Pending{id:bigint;resolve(r:Reply):void;reject(e:Error):void;timer:NodeJS.Timeout}
export class QuickAssistantHistoryClient{
 private pending?:Pending;private requestId=0n;private closed=false;private session='';private readonly exited:Promise<void>;
 private constructor(private readonly child:ChildProcessWithoutNullStreams,private readonly deadline:number){
  this.exited=new Promise(resolve=>child.once('close',()=>resolve()));
  const decoder=new FrameDecoder(frame=>this.receive(frame));
  child.stdout.on('data',(b:Buffer)=>{if(!this.closed)try{decoder.feed(b)}catch{this.fail()}});
  child.stdout.once('end',()=>this.fail());child.stderr.resume();child.on('error',()=>this.fail());child.stdin.on('error',()=>this.fail());child.once('close',()=>this.fail());
 }
 static async connect(approved:NativeIndependentLaunch,signal?:AbortSignal,deadline=20000){
  demand(!approved.workspaceBase&&!signal?.aborted&&Number.isFinite(deadline)&&deadline>=100&&deadline<=120000);
  const exact=await canonicalNativeIndependentLaunch(approved,approved.configRoot);
  demand(exact.executable===approved.executable&&exact.library===approved.library&&exact.configRoot===approved.configRoot&&!signal?.aborted);
  const env:NodeJS.ProcessEnv={};for(const key of ['SystemRoot','WINDIR','TEMP','TMP','TMPDIR','LANG','LC_ALL'])if(process.env[key]!==undefined)env[key]=process.env[key];
  const child=spawn(exact.executable,['--library',exact.library,'--quick-assistant-history-root',exact.configRoot],{cwd:path.dirname(exact.executable),env,stdio:['pipe','pipe','pipe'],shell:false,windowsHide:true});
  const c=new QuickAssistantHistoryClient(child,deadline),abort=()=>void c.dispose();signal?.addEventListener('abort',abort,{once:true});
  try{
   const r=await c.exchange({case:'initialize',value:{protocolVersion:1,clientName:'litshop-quick-assistant-history',host:{quickAssistantHistoryOwner:true}}});demand(r.case==='capabilities');const v=r.value;
   demand(v.protocolVersion===1&&v.libraryRead&&v.maxFrameBytes===MAX_FRAME&&v.quickAssistantHistoryRead&&uuid(v.quickAssistantHistorySession)&&!signal?.aborted&&
    !v.researchRead&&!v.researchProgress&&!v.researchArchiveOwner&&!v.agentSettingsOwner&&!v.inboundMcpOwner&&!v.independentChatRead&&!v.independentChatCreate&&!v.independentChatSession&&!v.independentAgentRuntime&&!v.nativeIndependentAgentOwner&&!v.nativeResearchOwner&&!v.nativeResidentVerification&&!v.nativeGraphControl&&!v.nativeTaskReplacement&&!v.nativeOwnerRulesRead&&!v.syntheticAgentRuntime&&!v.mutation&&!v.ownerSession&&!v.workspaceBridge&&!v.agentRuntimeBridge&&!v.eventSubscription&&!v.committedEventPoll&&!v.metadataRecovery);
   c.session=v.quickAssistantHistorySession;return c;
  }catch(e){await c.dispose();throw e}finally{signal?.removeEventListener('abort',abort)}
 }
 get isClosed(){return this.closed;}
 private receive(frame:Frame){
  const d=frame.direction,p=this.pending;demand(d.case==='applicationResponse'&&p&&d.value.requestId===p.id&&d.value.result.case!==undefined);
  this.pending=undefined;clearTimeout(p.timer);p.resolve(d.value.result);
 }
 private exchange(method:Method):Promise<Reply>{
  demand(!this.closed&&!this.pending&&this.requestId<BigInt(Number.MAX_SAFE_INTEGER));const id=++this.requestId;
  return new Promise((resolve,reject)=>{
   const timer=setTimeout(()=>this.fail(),this.deadline);this.pending={id,resolve,reject,timer};
   try{this.child.stdin.write(encode({direction:{case:'applicationRequest',value:{requestId:id,method}}}));}catch{this.fail()}
  });
 }
 private fail(){if(this.closed)return;this.closed=true;this.session='';const p=this.pending;this.pending=undefined;if(p){clearTimeout(p.timer);p.reject(new RpcProblem('Quick Assistant archive connection ended'));}this.child.stdin.end();}
 async dispose(){this.fail();const timer=new Promise<void>(resolve=>setTimeout(resolve,2000));await Promise.race([this.exited,timer]);if(this.child.exitCode===null&&this.child.signalCode===null)this.child.kill();}
 async list(before?:bigint){
  demand(this.session&&(!before||before>0n));const r=await this.exchange({case:'listQuickAssistantArchives',value:{ownerSession:this.session,before,limit:32}});
  demand(r.case==='quickAssistantArchivePage');const page=r.value;
  demand(page.chats.length<=32&&page.chats.every(validRow)&&new Set(page.chats.map(c=>c.chatId)).size===page.chats.length&&
    (page.nextBefore===undefined||page.nextBefore>0n&&page.chats.length===32&&(before===undefined||page.nextBefore<before)));
  return page;
 }
 async read(row:QuickAssistantArchiveSummary,cursor?:IndependentChatCursor):Promise<QuickAssistantArchiveHistory>{
  demand(this.session&&validRow(row));const r=await this.exchange({case:'readQuickAssistantArchive',value:{ownerSession:this.session,chatId:row.chatId,expectedRevision:row.revision,cursor,limit:32}});
  demand(r.case==='quickAssistantArchiveHistory');const page=r.value;demand(same(page.summary,row)&&page.chunks.length<=32);
  let index=cursor?.messageIndex??0,offset=cursor?.byteOffset??0,total=0;
  for(const c of page.chunks){demand(c.messageIndex===index&&c.byteOffset===offset&&index<row.messageCount&&text(c.text,32768));const size=Buffer.byteLength(c.text);total+=size;demand(total<=128*1024&&(size>0||c.messageComplete));if(c.messageComplete){index++;offset=0}else{offset+=size;}}
  demand(page.next?cursorMatches(page.next,index,offset)&&page.chunks.length>0&&index<row.messageCount:index===row.messageCount&&offset===0);
  return page;
 }
 async artifacts(row:QuickAssistantArchiveSummary){
  demand(this.session&&validRow(row));const r=await this.exchange({case:'listQuickAssistantArtifacts',value:{ownerSession:this.session,chatId:row.chatId,expectedRevision:row.revision}});
  demand(r.case==='quickAssistantArtifactIndex');const page=r.value;
  demand(same(page.summary,row)&&page.artifacts.length<=64&&new Set(page.artifacts.map(a=>a.artifactId)).size===page.artifacts.length&&page.artifacts.every(a=>uuid(a.artifactId)&&text(a.displayName,1024)&&!!a.displayName&&!/[\\/]/.test(a.displayName)&&a.byteCount>=0n&&a.byteCount<=16n*1024n*1024n));
  return page.artifacts;
 }
}
