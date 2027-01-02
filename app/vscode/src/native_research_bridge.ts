import {RpcProblem} from './rpc';
import {decodeNativeResearchIntent,decodeNativeResearchView,type NativeResearchOperation,type NativeResearchStatus,type NativeResearchView} from '../../../ui/webview/src/native-research-contract';
/** Native-selected objects remain extension-private. The transport adapter
 * binds these to the reviewed project+actor+view+revision+epoch, not a value
 * chosen by WebView. */
export interface NativeResearchChoice{readonly name:string}
export interface NativeResearchReceipt{readonly applied:boolean;readonly admittedTurn?:bigint;readonly historyPersisted:boolean;readonly historyPending?:boolean}
export interface NativeResearchPort<T extends NativeResearchChoice>{
 readonly isClosed:boolean;
 status(more?:boolean):Promise<NativeResearchStatus>;
 choices():Promise<ReadonlyArray<T>>;
 control(operation:Exclude<NativeResearchOperation,'refresh'|'more'|'graph'|'resident'|'newtask'>,text?:string,choice?:T):Promise<NativeResearchReceipt>;
}
export type NativeResearchWarning='unavailable'|'uncertain'|'archive-failed'|'stale';
/** The selected actor is fixed by the trusted panel/daemon for its lifetime.
 * A view cannot select another actor or submit an approval. Reclaim reason
 * is entered in a trusted native widget, never read from a WebView flag. */
export class NativeResearchBridge<T extends NativeResearchChoice>{
 private current?:NativeResearchView;private revision=0;private active=false;private retired=false;private disposed=false;private ready=false;private timer?:ReturnType<typeof setTimeout>;
 private refreshing=false;private rejectedDuringRefresh=false;
 constructor(private readonly client:NativeResearchPort<T>,private readonly locale:NativeResearchView['locale'],
 private readonly select:(profiles:ReadonlyArray<T>)=>Promise<T|undefined>,
 private readonly reason:()=>Promise<string|undefined>,private readonly post:(view:NativeResearchView)=>void,
 private readonly warn:(kind:NativeResearchWarning)=>void,private readonly graph?:()=>Promise<void>,private readonly resident?:()=>Promise<void>,private readonly replacement?:()=>Promise<'applied'|'cancelled'|'uncertain'>){}
 private stopTimer(){if(this.timer)clearTimeout(this.timer);this.timer=undefined}
 private schedule(){this.stopTimer();if(!this.disposed&&!this.retired&&!this.active&&this.current&&(!this.current.state.workerReaped||this.current.state.reclaim==='requested'||this.current.state.reclaim==='approved'))this.timer=setTimeout(()=>void this.refresh(),250)}
 private publish(busy:boolean,clearDraft?:string){
  if(!this.current||this.disposed)return;
  const next=decodeNativeResearchView({...this.current,busy,...(clearDraft!==undefined?{clearDraft}:{})});
  if(!next){this.fail('unavailable');return}this.post(next);
 }
 private async read(more=false){
  const s=await this.client.status(more);if(this.disposed||this.client.isClosed)return;
  const next=decodeNativeResearchView({version:1,type:'nativeResearch.snapshot',revision:++this.revision,locale:this.locale,busy:false,...s});
  if(!next||this.current&&(next.kind!==this.current.kind||next.role!==this.current.role))throw Error('Native research actor presentation changed');this.current=next;
 }
 private async refresh(){
  if(this.disposed||this.retired||this.active)return;this.active=true;this.refreshing=true;this.rejectedDuringRefresh=false;this.stopTimer();
  try{await this.read();this.publish(false);if(!this.disposed&&this.rejectedDuringRefresh)this.warn('stale')}catch{this.fail('unavailable')}finally{this.refreshing=false;this.rejectedDuringRefresh=false;this.active=false;this.schedule()}
 }
 /** Serialize a native-only Rules read with ordinary status polls. No UI
  * message can call this; it does not rebind or consume an actor view. */
 async runNativeRead<T>(work:()=>Promise<T>):Promise<T|undefined>{
  if(this.disposed||this.retired||this.active||!this.ready||!this.current||this.client.isClosed)return;
  this.active=true;this.stopTimer();this.publish(true);
  try{const value=await work();return this.disposed||this.client.isClosed?undefined:value}
  finally{this.active=false;if(!this.disposed&&!this.client.isClosed)this.publish(false);this.schedule()}
 }
 /** A real native editor command shares the same poll/control serialization.
  * No WebView can call this or supply a source. Do not silently retry. */
 async runNativeExclusive(work:()=>Promise<void>):Promise<boolean>{
  if(this.disposed||this.active||!this.ready||!this.current||this.current.kind!=='coordinator'||!this.current.canControlResident||this.client.isClosed)return false;
  this.active=true;this.stopTimer();this.publish(true);
  try{await work();await this.read();return true}finally{this.active=false;this.publish(false);this.schedule()}
 }
 async receive(raw:unknown){
  if(this.disposed||this.client.isClosed||this.retired)return;const i=decodeNativeResearchIntent(raw);if(!i)return;
  if(i.type==='nativeResearch.ready'){if(this.ready)return;this.ready=true;await this.refresh();return}
  if(!this.ready||!this.current)return;
  if(this.active||i.revision!==this.current.revision){
   // An exact click racing a status read cannot reuse that read's later
   // authority. Report definite non-admission once the fresh state arrives;
   // never queue or silently retry the click.
   if(this.refreshing)this.rejectedDuringRefresh=true;
   else if(!this.active){this.publish(false);this.warn('stale')}
   return
  }
  const expected=this.current,op=i.operation,eligible=()=>op==='start'?this.current?.state.canStart:op==='send'?this.current?.state.canSend:op==='stop'?this.current?.state.canStop:op==='close'?this.current?.state.canClose:op==='reclaim'?this.current?.state.canReclaim:false;
  this.active=true;this.stopTimer();this.publish(true);let started=false,clearDraft:string|undefined;
  try{
   if(op==='newtask'){
    if(expected.kind!=='manual'||!expected.canReplaceTask||!this.replacement)return;
    const result=await this.replacement();
    if(result==='cancelled'){await this.read();return}
    // The old revision was consumed, or the commit outcome is unknown.
    // Keep the already-loaded historical view inert; a fresh read of the
    // now-stale old scope must not turn a durable receipt into UI failure.
    this.retired=true;this.current={...expected,revision:++this.revision,busy:false,canReplaceTask:undefined,replacementOutcome:result,hasMore:false,...(expected.hasMore?{historyIssue:'limited' as const}:{}),state:{...expected.state,canStart:false,canSend:false,canStop:false,canClose:false,canReclaim:false}};
    if(result==='applied')clearDraft='/newtask';return;
   }
   if(op==='resident'){if(expected.kind==='coordinator'&&expected.canControlResident&&this.resident){await this.resident();await this.read()}return}
   if(op==='graph'){if(expected.kind==='coordinator'&&expected.canControlGraph&&this.graph){await this.graph();await this.read()}return}
   if(op==='refresh'||op==='more'){if(op==='refresh'||expected.hasMore)await this.read(op==='more');return}
   if(!eligible())return;
   let choice:T|undefined,text=i.text;
   if(op==='start'){
    const choices=await this.client.choices();choice=await this.select(choices);
    if(this.disposed||this.client.isClosed||choice===undefined||!choices.includes(choice))return;
   }else if(op==='reclaim'){
    text=await this.reason();if(this.disposed||this.client.isClosed||text===undefined||!text.trim()||Buffer.byteLength(text)>1024||Array.from(text).length>128||/[\u0000-\u001f\u007f-\u009f]/u.test(text))return;
   }
   // Do not refresh/rebind after a native review widget. A changed actor or
   // task terminal revision is a definite stale action, not a new approval.
   if(this.current!==expected||this.disposed||this.client.isClosed||!eligible())return;
   started=true;const r=await this.client.control(op,text,choice);
   if(!r.applied||(op==='send'&&!(r.admittedTurn!==undefined&&r.admittedTurn>0n)))throw Error('Unconfirmed native research admission');
   if(op==='send')clearDraft=i.text;
   // Main admission can precede durable transcript verification; only the
   // manual catalog has an immediate persisted-message receipt. In both
   // cases an admitted prompt is never replayed.
   if(!r.historyPersisted&&!(expected.kind==='coordinator'&&op==='send'&&r.historyPending===true)){this.fail('archive-failed');return}
   await this.read();
  }catch(error){
   if(started&&error instanceof RpcProblem&&[-32142,-32141,-32152,-32151,-32602].includes(error.code??0)){
    try{await this.read();this.warn('stale')}catch{this.fail('unavailable')}return;
   }
   this.fail(started?'uncertain':'unavailable');
  }finally{this.active=false;this.publish(false,clearDraft);this.schedule()}
 }
 private fail(kind:NativeResearchWarning){
  this.stopTimer();this.warn(kind);if(this.current){
   this.current={...this.current,revision:++this.revision,busy:true,canReplaceTask:undefined,state:{...this.current.state,phase:'failed',canStart:false,canSend:false,canStop:false,canClose:false,canReclaim:false,archiveFailed:kind==='archive-failed'||this.current.state.archiveFailed,activeText:undefined,previewTruncated:false}};
   this.post(this.current);
  }this.disposed=true;
 }
 unavailable(){if(!this.disposed)this.fail('unavailable')}
 dispose(){this.disposed=true;this.stopTimer();this.current=undefined}
}
