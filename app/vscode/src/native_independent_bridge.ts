import {RpcProblem} from './rpc';
import {decodeNativeIndependentIntent,decodeNativeIndependentView,type NativeIndependentView} from '../../../ui/webview/src/native-independent-contract';
import type {NativeIndependentProfileChoice} from '../../../crates/litshop-rpc/proto/generated/ts/litshop/application/v1/application_pb';
import type {NativeIndependentAgentClient} from './native_independent_agent';
// Native controller owns the selected client, review callbacks and generation.
// A WebView revision is merely a stale-view fence, never launch authority.
export class NativeIndependentBridge{
 private current?:NativeIndependentView;private revision=0;private active=false;private disposed=false;private ready=false;private timer?:ReturnType<typeof setTimeout>;
 private refreshing=false;private rejectedDuringRefresh=false;
 constructor(private readonly client:Pick<NativeIndependentAgentClient,'status'|'control'|'profiles'|'isClosed'>,private readonly locale:NativeIndependentView['locale'],
 private readonly choose:(profiles:ReadonlyArray<NativeIndependentProfileChoice>)=>Promise<NativeIndependentProfileChoice|undefined>,
 private readonly post:(view:NativeIndependentView)=>void,private readonly warn:(kind:'unavailable'|'uncertain'|'archive-failed'|'stale')=>void){}
 private stopTimer(){if(this.timer)clearTimeout(this.timer);this.timer=undefined}
 private schedule(){
  this.stopTimer();const state=this.current?.state;
  // The daemon can report a terminal protocol phase before the OS worker
  // is reaped. Keep reading that exact owner until it releases the actor;
  // terminal phase alone is not authority to start a replacement.
  if(!this.disposed&&!this.active&&state&&(!state.workerReaped&&['opening','running','closing','closed','failed'].includes(state.phase)))this.timer=setTimeout(()=>void this.refresh(),250)
 }
 private publish(busy:boolean,clearDraft?:string){
  if(!this.current||this.disposed)return;
  const next={...this.current,busy,...(clearDraft===undefined?{}:{clearDraft})};
  const valid=decodeNativeIndependentView(next);if(!valid){this.fail('unavailable');return}
  this.post(valid);
 }
 private async read(more=false){
  const snapshot=await this.client.status(more);if(this.disposed||this.client.isClosed)return;
  const next=decodeNativeIndependentView({version:1,type:'nativeChat.snapshot',revision:++this.revision,locale:this.locale,state:snapshot.state,history:snapshot.history,busy:false});
  if(!next)throw Error('Invalid native snapshot');
  this.current=next;
 }
 private async refresh(){
  if(this.disposed||this.active)return;
  this.active=true;this.refreshing=true;this.rejectedDuringRefresh=false;this.stopTimer();
  try{await this.read();this.publish(false);if(!this.disposed&&this.rejectedDuringRefresh)this.warn('stale')}catch{this.fail('unavailable')}finally{this.refreshing=false;this.rejectedDuringRefresh=false;this.active=false;this.schedule()}
 }
 async receive(raw:unknown){
  if(this.disposed||this.client.isClosed)return;
  const intent=decodeNativeIndependentIntent(raw);if(!intent)return;
  if(intent.type==='nativeChat.ready'){
   if(this.ready)return;this.ready=true;await this.refresh();return;
  }
  if(!this.ready||!this.current)return;
  // No queue, auto retry, or rebinding to newer actor behind a stale click.
  if(this.active||intent.revision!==this.current.revision){
   // An exact click racing a status read cannot reuse that read's later
   // authority. Report definite non-admission once the fresh state arrives;
   // never queue or silently retry the click.
   if(this.refreshing)this.rejectedDuringRefresh=true;
   else if(!this.active){this.publish(false);this.warn('stale')}
   return
  }
  this.active=true;this.stopTimer();this.publish(true);
  const op=intent.operation,state=this.current.state;
  let sent:string|undefined,admitted=false,controlStarted=false;
  try{
   if(op==='refresh'||op==='more'){if(op==='refresh'||this.current.history.at(-1)?.next)await this.read(op==='more');return}
   if(op==='start'){
    if(!state.canStart)return;
    const profiles=await this.client.profiles();
    const choice=await this.choose(profiles);
    if(this.disposed||this.client.isClosed||!choice)return;
    if(!profiles.includes(choice))return;
    // Reacquire actual current status after a possibly long native picker.
    await this.read();
    if(this.disposed||!this.current?.state.canStart)return;
    controlStarted=true;const r=await this.client.control(op,undefined,choice);admitted=r.applied;
    if(admitted&&!r.historyPersisted){this.fail('archive-failed');return}
   }else{
    if(!(op==='send'?state.canSend:op==='stop'?state.canStop:state.canClose))return;
    controlStarted=true;const r=await this.client.control(op,intent.text);admitted=r.applied;
    if(admitted&&op==='send')sent=intent.text;
    if(admitted&&!r.historyPersisted){this.fail('archive-failed');return}
   }
   await this.read();
  }catch(error){
   if(controlStarted&&error instanceof RpcProblem&&[-32142,-32141,-32602].includes(error.code??0)){
    // Explicit backend pre-admission denial/stale view. Refresh once; no
    // replay of the click and no claim that the provider received anything.
    try{await this.read();if(op!=='start'||error.code!==-32142)this.warn('stale');return}catch{this.fail('unavailable');return}
   }
   // A transport failure after dispatch is uncertain; never send again
   // implicitly, even if a subsequent snapshot appears unchanged.
   this.fail(controlStarted?'uncertain':'unavailable');
  }finally{this.active=false;this.publish(false,sent);this.schedule()}
 }
 private fail(kind:'unavailable'|'uncertain'|'archive-failed'|'stale'){
  this.stopTimer();this.warn(kind);
  if(this.current){
   const state={...this.current.state,phase:'failed' as const,canStart:false,canSend:false,canStop:false,canClose:false,archiveFailed:kind==='archive-failed'||this.current.state.archiveFailed};
   this.current={...this.current,state,revision:++this.revision,busy:true};this.post(this.current);
  }
  this.disposed=true;
 }
 unavailable(){if(!this.disposed)this.fail('unavailable')}
 dispose(){this.disposed=true;this.stopTimer();this.current=undefined}
}
