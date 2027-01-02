import {computed,DestroyRef,inject,Injectable,signal} from '@angular/core';
import {decodeSyntheticControl,decodeSyntheticView,syntheticIntent,sameSyntheticRef,type SyntheticAgentView,type SyntheticControl} from '../../../../src/synthetic-agent-contract.js';
import type {CommandEnvelope} from '../../../../src/contracts.js';
import type {ResearchComposerHost} from '../research-composer';
import {SYNTHETIC_FIXTURE_TRANSPORT,SyntheticHttpError} from './synthetic-fixture-transport';

const phases={disconnected:'未连接',opening:'连接中',ready:'就绪',running:'运行中',closing:'关闭中',closed:'已关闭',failed:'失败'};
const record=(v:unknown):v is Record<string,unknown>=>!!v&&typeof v==='object'&&!Array.isArray(v);
const sequence=(v:unknown):v is string=>typeof v==='string'&&/^[1-9][0-9]{0,19}$/.test(v)&&BigInt(v)<=18446744073709551615n;
function validSuccess(raw:unknown,c:SyntheticControl):SyntheticAgentView|undefined{
 if(!record(raw)||Object.keys(raw).some(k=>k!=='view'&&k!=='admittedTurn'))return;
 const next=decodeSyntheticView(raw['view']);if(!next)return;
 if(c.operation==='send'){
  if(!sequence(raw['admittedTurn'])||next.snapshot.submissionResult?.requestId!==c.requestId||next.snapshot.submissionResult.accepted!==true)return;
 }else if(raw['admittedTurn']!==undefined||next.snapshot.submissionResult!==undefined)return;
 return next;
}
function exactSuccessor(prior:SyntheticAgentView,next:SyntheticAgentView):boolean{
 const a=prior.session,b=next.session;
 // Both the native view UUID and its outer revision are one-use, not a
 // persistent conversation identity. The native runtime issues a fresh UUID
 // on every status read. Do not mistake it for an actor replacement.
 return b.ownerSession===a.ownerSession&&b.projectId===a.projectId&&b.projectGeneration===a.projectGeneration&&b.profileId===a.profileId&&
  b.viewId!==a.viewId&&next.snapshot.revision>prior.snapshot.revision&&BigInt(b.runtimeRevision)>=BigInt(a.runtimeRevision)&&
  (a.conversationId===undefined||b.conversationId===a.conversationId)&&(a.sessionEpoch===undefined||b.sessionEpoch===a.sessionEpoch)&&
  (!prior.workerReaped||next.workerReaped);
}
@Injectable()
export class SyntheticFixtureStore implements ResearchComposerHost{
 private readonly transport=inject(SYNTHETIC_FIXTURE_TRANSPORT);
 private readonly current=signal<SyntheticAgentView|null>(null);
 private readonly busyState=signal(false);
 private readonly retiredState=signal(false);
 private readonly feedback=signal('');
 private readonly rejected=signal<CommandEnvelope|null>(null);
 private started=false;private timer?:ReturnType<typeof setTimeout>;private request?:AbortController;
 readonly snapshot=computed(()=>this.current()?.snapshot??null);
 readonly busy=this.busyState.asReadonly();
 readonly retired=this.retiredState.asReadonly();
 readonly rejection=this.rejected.asReadonly();
 readonly status=computed(()=>{
  const v=this.current(),message=this.feedback();
  if(!v)return message||'未连接';
  const actual=phases[v.phase]+(v.archiveFailed?' · 记录失败':v.historyTruncated?' · 历史不完整':'');
  return message?actual+' · '+message:actual;
 });
 readonly canClose=computed(()=>{
  const v=this.current();return !!v?.session.conversationId&&!v.workerReaped&&v.phase!=='closing'&&!this.retired()&&!this.busy();
 });
 constructor(){inject(DestroyRef).onDestroy(()=>this.retire());}
 start():void{
  if(this.started||this.retired())return;this.started=true;
  if(!this.transport.available){this.retire('需要独立验收会话');return;}
  this.run(undefined);
 }
 send(intent:CommandEnvelope):boolean{
  const current=this.current();
  if(!current||this.retired()||this.busy()){if(!this.retired())this.feedback.set('状态正在更新，请重试');return false;}
  let control:SyntheticControl|undefined;
  try{control=syntheticIntent(current,intent);}catch{return false;}
  if(!control){this.feedback.set('当前操作不可用（输入上限 4096 字节）');return false;}
  return this.run(control,intent);
 }
 close():boolean{
  const v=this.current();
  if(!this.canClose()||!v)return false;
  const control=decodeSyntheticControl({session:v.session,viewRevision:v.snapshot.revision,requestId:'close-'+v.snapshot.revision,operation:'close'});
  return !!control&&this.run(control);
 }
 clearRejection(intent:CommandEnvelope){if(this.rejected()===intent)this.rejected.set(null);}
 retire(message?:string):void{
  if(this.timer!==undefined){clearTimeout(this.timer);this.timer=undefined;}
  this.request?.abort();this.request=undefined;this.busyState.set(false);this.retiredState.set(true);
  if(message)this.feedback.set(message);
 }
 private apply(raw:unknown,admitted=false):boolean{
  const next=decodeSyntheticView(structuredClone(raw)),prior=this.current();
  if(!next||!admitted&&next.snapshot.submissionResult!==undefined||prior&&!exactSuccessor(prior,next))return false;
  this.current.set(next);this.feedback.set('');
  if(next.workerReaped)this.retiredState.set(true);
  return true;
 }
 private schedule(){
  const v=this.current();if(this.retired()||this.busy()||!v||!['opening','running','closing'].includes(v.phase))return;
  this.timer=setTimeout(()=>{this.timer=undefined;this.run(undefined);},200);
 }
 private run(control:SyntheticControl|undefined,intent?:CommandEnvelope):boolean{
  if(this.retired()||this.busy())return false;
  const v=this.current();
  // Exact selected status; no rebasing after a poll and no synthesized receipt.
  if(control&&(!v||control.viewRevision!==v.snapshot.revision||!sameSyntheticRef(control.session,v.session)))return false;
  if(this.timer!==undefined){clearTimeout(this.timer);this.timer=undefined;}
  const request=new AbortController();this.request=request;this.busyState.set(true);this.feedback.set('');
  void this.execute(request,control,intent).finally(()=>{
   if(this.request!==request)return;
   this.request=undefined;this.busyState.set(false);this.schedule();
  });
  return true;
 }
 private alive(r:AbortController){return this.request===r&&!r.signal.aborted&&!this.retired();}
 private async execute(r:AbortController,c?:SyntheticControl,intent?:CommandEnvelope){
  try{
   const raw=await this.transport.request(c,r.signal);if(!this.alive(r))return;
   if(c){const next=validSuccess(raw,c);if(!next||!this.apply(next,c.operation==='send'))throw new SyntheticHttpError(503);}
   else if(!this.apply(raw))throw new SyntheticHttpError(503);
  }catch(error){
   if(!this.alive(r))return;
   // Only explicit known pre-admission refusal permits unlocking an unsent
   // draft. Never retry a command after an uncertain delivery.
   if(c&&error instanceof SyntheticHttpError&&(error.status===400||error.status===409)){
    if(intent)this.rejected.set(intent);
    try{const next=await this.transport.request(undefined,r.signal);if(!this.alive(r))return;if(!this.apply(next))throw new SyntheticHttpError(503);this.feedback.set('状态已更新，请重试');}
    catch{if(this.alive(r))this.retire('状态不可用');}
   }else this.retire(c?'操作结果未确认':'状态不可用');
  }
 }
}
