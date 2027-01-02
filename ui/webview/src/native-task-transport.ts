// Actual closed native top-level task transport. No HTTP, arbitrary host
// method, provider credentials, path or agent profile in this lane.
import {decodeNativeTaskSelection,decodeNativeTaskSnapshot,decodeNativeTaskReceipt,nativeTaskSnapshotAdvances,nativeTaskSnapshotWitness,nativeTaskConfigurationChoice,validNativeTaskInput,type NativeTaskSelection,type NativeTaskSnapshot,type NativeTaskSelectIntent,type NativeTaskActionIntent,type NativeTaskPort} from './native-task-port.js';
interface WebviewChannel{postMessage(message:unknown):void;addEventListener(type:'message',listener:(event:{data:unknown})=>void):void;removeEventListener(type:'message',listener:(event:{data:unknown})=>void):void}
export type NativeTaskTransportEdge='ready'|'clear'|'withdraw'|'snapshot'|'refresh';
export type NativeTaskSelectionHint={kind:'task';projectId:string;generation:string;taskId:string}|{kind:'coordinator';projectId:string;generation:string;conversationId:string}|{kind:'independent';chatId:string};
const PRIVATE_ENTRY='https://litshop.localhost/browser.html';
const record=(value:unknown):value is Record<string,unknown>=>value!==null&&typeof value==='object'&&!Array.isArray(value);
const exact=(value:Record<string,unknown>,keys:string[])=>Object.keys(value).length===keys.length&&keys.every(k=>Object.hasOwn(value,k));
const rev=(value:unknown):value is number=>typeof value==='number'&&Number.isSafeInteger(value)&&value>0;
export const isNativeTaskOfferId=(value:unknown):value is string=>typeof value==='string'&&/^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/.test(value);
const same=(a:NativeTaskSelection|undefined,b:NativeTaskSelection|undefined)=>JSON.stringify(a)===JSON.stringify(b);
const key=(s:NativeTaskSelection|NativeTaskSelectionHint)=>s.kind==='independent'?'chat/'+s.chatId:s.kind+'/'+s.projectId+'/'+s.generation+'/'+(s.kind==='task'?s.taskId:s.conversationId);
type Pending={id:number;epoch:number;selection:NativeTaskSelection;operation:'select'|'connect'|'send'|'stop'|'close'|'choose_model'|'choose_thinking';revision?:number;resolve:(raw:unknown)=>void;timer:ReturnType<typeof setTimeout>};
interface Permit{epoch:number;key:string;deadline:number}
interface OfferWait{selection:NativeTaskSelection;proof:Permit;offerId:string;resolve:(armed:boolean)=>void;timer:ReturnType<typeof setTimeout>}
export class NativeTaskTransport implements NativeTaskPort{
 private serial=0;private enabled=false;private request=0;private disposed=false;
 private presented?:NativeTaskSelection;private snapshot?:NativeTaskSnapshot;private early?:NativeTaskSnapshot;private earlyWitness?:NativeTaskSnapshot;private offered=new Map<string,NativeTaskSelection>();private expectedOfferId?:string;private admittedOfferId?:string;private readGeneration=0;private waiting?:OfferWait;
 private highest=0;private consumed=0;private observed?:NativeTaskSnapshot;private pendingRequest?:Pending;private armed?:{deadline:number;offerId:string};
 private permits=new WeakMap<object,Permit>();
 private readonly receiveMessage=(event:{data:unknown})=>this.receive(event.data);
 constructor(private readonly channel:WebviewChannel,private readonly changed:(edge:NativeTaskTransportEdge,snapshot?:NativeTaskSnapshot)=>void,
  private readonly gesture:()=>boolean,private readonly disposeGesture:()=>void=()=>{},private readonly timeoutMs=10_000){
  if(!Number.isFinite(timeoutMs)||timeoutMs<=0||timeoutMs>10_000)throw Error('Invalid task transport deadline');
  channel.addEventListener('message',this.receiveMessage);
 }
 epoch():number|undefined{return !this.disposed&&this.enabled?this.serial:undefined}
 pending():boolean{return this.pendingRequest!==undefined||this.waiting!==undefined}
 running():boolean{return this.snapshot?.projection.canStop===true&&!this.pending()}
 /** Local trusted gesture captured synchronously before asynchronous read.
  * Its exact logical row is checked against the final actual read projection.
  * Non-serialized, one use, never survives a physical clear/ready edge. */
 captureSelection(hint:NativeTaskSelectionHint):object|undefined{
  const epoch=this.epoch();if(epoch===undefined||this.pending()||!this.gesture())return;
  const token={};this.permits.set(token,{epoch,key:key(hint),deadline:performance.now()+this.timeoutMs});return token
 }
 /** Invalidate before any new noncapability read. Do not abandon an
  * in-flight job or clear its timeout: the caller must fence reads then. */
 invalidateSelection(){
  if(this.pending())return false;
  this.presented=undefined;this.snapshot=undefined;this.early=undefined;this.earlyWitness=undefined;this.offered.clear();this.expectedOfferId=undefined;this.admittedOfferId=undefined;this.armed=undefined;return true
 }
 /** A local noncapability read start returns its move-by-convention completion
  * closure. Only the native transport's actual successful response header
  * can set this exact read's offer ID; late earlier responses cannot bind. */
 beginRead():((offerId:string|undefined)=>void)|undefined{
  if(!this.invalidateSelection()||this.readGeneration===Number.MAX_SAFE_INTEGER)return;
  const marker=++this.readGeneration,epoch=this.epoch();let used=false;
  return offerId=>{if(used)return;used=true;if(!this.disposed&&this.readGeneration===marker&&epoch!==undefined&&epoch===this.epoch())this.expectedOfferId=isNativeTaskOfferId(offerId)?offerId:undefined}
 }
 /** Only after the final verified selected-row/history read. Unsolicited
  * actual owner observation may arrive before the frontend fetch settles;
  * one bounded early snapshot is applied only on exact selected coordinates. */
 async present(epoch:number|undefined,raw:NativeTaskSelection,permit?:object):Promise<boolean>{
  const selection=decodeNativeTaskSelection(raw);
  if(epoch===undefined||epoch!==this.epoch()||!selection||this.pending())return false;
  const offerId=this.expectedOfferId;if(!offerId)return false;
  this.presented=selection;this.armed=undefined;
  const proof=permit?this.permits.get(permit):undefined;if(permit)this.permits.delete(permit);
  if(this.snapshot&&!same(this.snapshot.selection,selection))this.snapshot=undefined;
  const early=this.early,witness=this.earlyWitness;this.early=undefined;this.earlyWitness=undefined;
  if(early&&same(early.selection,selection)&&this.acceptSnapshot(early,true)&&witness)
   this.observed=nativeTaskSnapshotWitness(witness,early);
  // An actual already-selected actor needs no repeated native navigation.
  if(this.snapshot||!proof||proof.epoch!==epoch||proof.key!==key(selection)||proof.deadline<=performance.now())return false;
  if(same(this.offered.get(offerId),selection)){this.armed={deadline:proof.deadline,offerId};this.offered.delete(offerId);return true}
  // Physical host emits this only after the verified response has been
  // offered and installed. A click may wait for the exact matching offer;
  // an unsolicited offer alone is never a selection gesture.
  return new Promise(resolve=>{
   const w:OfferWait={selection,proof,offerId,resolve,timer:setTimeout(()=>{this.finishOffer(w,false);if(this.epoch()===proof.epoch)this.changed('refresh')},Math.max(0,proof.deadline-performance.now()))};this.waiting=w
  })
 }
 private finishOffer(w:OfferWait,armed:boolean){
  if(this.waiting!==w)return;clearTimeout(w.timer);this.waiting=undefined;
  const valid=armed&&w.proof.epoch===this.epoch()&&w.offerId===this.expectedOfferId&&same(w.selection,this.presented)&&w.proof.deadline>performance.now()&&!this.snapshot;
  this.armed=valid?{deadline:w.proof.deadline,offerId:w.offerId}:undefined;if(valid)this.offered.delete(w.offerId);
  w.resolve(valid);
 }

 private acceptSnapshot(value:NativeTaskSnapshot,notify:boolean):boolean{
  if(value.projection.revision<=this.consumed||value.projection.revision<this.highest)return false;
  if((value.projection.revision===this.highest&&!this.snapshot)||!nativeTaskSnapshotAdvances(this.observed,value))return false;
  if(!this.expectedOfferId||!same(value.selection,this.presented)||this.admittedOfferId!==this.expectedOfferId&&!same(this.offered.get(this.expectedOfferId),value.selection))return false;
  this.highest=value.projection.revision;this.snapshot=value;this.observed=nativeTaskSnapshotWitness(this.observed,value);
  if(notify)this.changed('snapshot',value);return true
 }
 private settle(p:Pending,value:unknown,refresh:boolean){
  if(this.pendingRequest!==p)return;
  clearTimeout(p.timer);this.pendingRequest=undefined;p.resolve(value);
  if(refresh)queueMicrotask(()=>{if(!this.disposed&&p.epoch===this.epoch())this.changed('refresh')});
 }
 private edge(enabled:boolean){
  const pending=this.pendingRequest;if(pending)this.settle(pending,undefined,false);if(this.waiting)this.finishOffer(this.waiting,false);
  this.presented=undefined;this.snapshot=undefined;this.early=undefined;this.earlyWitness=undefined;this.observed=undefined;this.offered.clear();this.expectedOfferId=undefined;this.admittedOfferId=undefined;this.armed=undefined;this.permits=new WeakMap();
  if(this.serial===Number.MAX_SAFE_INTEGER){this.enabled=false;this.changed('clear');return}
  this.serial++;this.enabled=enabled;this.changed(enabled?'ready':'clear')
 }
 private receive(raw:unknown){
  if(this.disposed||!record(raw)||raw.version!==1)return;
  if((raw.type==='workbench.task.ready'||raw.type==='workbench.task.clear')&&exact(raw,['version','type'])){this.edge(raw.type==='workbench.task.ready');return}
  if(this.epoch()===undefined)return;
  if(raw.type==='workbench.task.offered'&&exact(raw,['version','type','selection','offerId'])){
   const selection=decodeNativeTaskSelection(raw.selection),offerId=raw.offerId;if(!selection||!isNativeTaskOfferId(offerId)||this.pendingRequest)return;
   // Retain only a bounded set of possible response/event orderings. A
   // stale same-coordinate event has no authority without the exact header.
   if(this.offered.size>=4&&!this.offered.has(offerId))this.offered.delete(this.offered.keys().next().value!);
   this.offered.set(offerId,selection);
   const w=this.waiting;if(w&&w.offerId===offerId&&same(w.selection,selection))this.finishOffer(w,true);
   return
  }
  if(raw.type==='workbench.task.withdraw'&&exact(raw,['version','type'])){
   const had=this.snapshot!==undefined;this.snapshot=undefined;this.early=undefined;this.earlyWitness=undefined;this.changed('withdraw');
   if(had&&!this.pending())this.changed('refresh');return
  }
  if(raw.type==='workbench.task.snapshot'&&exact(raw,['version','type','requestId','snapshot'])){
   const value=decodeNativeTaskSnapshot(raw.snapshot);if(!value)return;
   const p=this.pendingRequest;
   if(raw.requestId===null){
    if(p)return;
    if(!this.presented){if(value.projection.revision>this.highest&&nativeTaskSnapshotAdvances(this.earlyWitness,value)){this.early=value;this.earlyWitness=nativeTaskSnapshotWitness(this.earlyWitness,value);}return}
    if(this.acceptSnapshot(value,true)&&this.waiting)this.finishOffer(this.waiting,false);return
   }
   if(!rev(raw.requestId)||!p||p.id!==raw.requestId||p.operation!=='select'||p.epoch!==this.epoch()||!same(p.selection,value.selection)||!this.acceptSnapshot(value,false))return;
   this.settle(p,value,false);return
  }
  const p=this.pendingRequest;if(!p||raw.requestId!==p.id||p.epoch!==this.epoch())return;
  if(raw.type==='workbench.task.unavailable'&&exact(raw,['version','type','requestId'])){this.snapshot=undefined;this.expectedOfferId=undefined;this.admittedOfferId=undefined;this.offered.clear();this.settle(p,undefined,p.operation!=='connect');return}
  if(raw.type==='workbench.task.result'&&exact(raw,['version','type','requestId','receipt'])&&p.operation!=='select'){
   const receipt=decodeNativeTaskReceipt(raw.receipt);
   if(!receipt||receipt.revision!==p.revision||receipt.outcome!=='unknown'&&receipt.outcome!==(p.operation==='send'?'prompt_admitted':p.operation==='connect'?'review_opened':'requested'))return;
   // Connect is review-only. Do not poll or infer a running actor from
   // opening the native review. Physical clear/ready after actual return
   // is the only automatic resumption; otherwise the user may reselect.
   this.settle(p,receipt,p.operation!=='connect');
  }
 }
 private post(selection:NativeTaskSelection,operation:Pending['operation'],payload:NativeTaskSelectIntent|NativeTaskActionIntent,timeout=this.timeoutMs,offerId?:string):Promise<unknown>{
  const epoch=this.epoch();if(epoch===undefined||this.pending()||this.request===Number.MAX_SAFE_INTEGER)return Promise.resolve(undefined);
  const id=++this.request;
  return new Promise(resolve=>{
   const p:Pending={id,epoch,selection,operation,revision:'revision' in payload?payload.revision:undefined,resolve,timer:setTimeout(()=>{
    this.snapshot=undefined;this.armed=undefined;this.expectedOfferId=undefined;this.admittedOfferId=undefined;this.offered.clear();this.settle(p,undefined,p.operation!=='connect')
   },timeout)};
   this.pendingRequest=p;
   try{this.channel.postMessage({version:1,type:operation==='select'?'workbench.task.select':'workbench.task.intent',requestId:id,...(operation==='select'?{offerId}:{}),payload})}
   catch{/* Effect admission may be uncertain; one bounded timeout, no retry. */}
  })
 }
 select(intent:NativeTaskSelectIntent):Promise<unknown>{
  const selection=this.presented;
  const armed=this.armed;
  if(!armed||armed.deadline<=performance.now()||armed.offerId!==this.expectedOfferId||!selection||!record(intent)||!exact(intent,['version','type','selection'])||intent.version!==1||intent.type!=='nativeOwner.select'||!same(decodeNativeTaskSelection(intent.selection),selection)||this.pending())return Promise.resolve(undefined);
  this.armed=undefined;this.snapshot=undefined;this.admittedOfferId=armed.offerId;
  return this.post(selection,'select',{version:1,type:'nativeOwner.select',selection},Math.min(this.timeoutMs,Math.max(1,armed.deadline-performance.now())),armed.offerId)
 }
 action(intent:NativeTaskActionIntent):Promise<unknown>{
  const selection=this.presented,p=this.snapshot?.projection;
  if(!this.gesture()||!selection||!p||this.epoch()===undefined||this.pending()||!record(intent)||intent.version!==1||intent.type!=='nativeOwner.intent'||intent.revision!==p.revision||p.revision<=this.consumed)return Promise.resolve(undefined);
  let payload:NativeTaskActionIntent;
  if(intent.operation==='send'&&p.canSend&&exact(intent,['version','type','revision','operation','text'])&&validNativeTaskInput(intent.text,selection.kind))payload={version:1,type:'nativeOwner.intent',revision:p.revision,operation:'send',text:intent.text};
  else if((intent.operation==='connect'&&p.canConnect||intent.operation==='stop'&&p.canStop||intent.operation==='close'&&p.canClose)&&exact(intent,['version','type','revision','operation']))payload={version:1,type:'nativeOwner.intent',revision:p.revision,operation:intent.operation};
  else if((intent.operation==='choose_model'||intent.operation==='choose_thinking')&&exact(intent,['version','type','revision','operation','choice'])&&nativeTaskConfigurationChoice(this.snapshot,intent.operation,intent.choice))
   payload={version:1,type:'nativeOwner.intent',revision:p.revision,operation:intent.operation,choice:intent.choice};
  else return Promise.resolve(undefined);
  this.consumed=p.revision;this.snapshot=undefined;this.armed=undefined;return this.post(selection,payload.operation,payload)
 }
 dispose(){
  if(this.disposed)return;this.disposed=true;this.enabled=false;this.armed=undefined;this.snapshot=undefined;this.early=undefined;this.earlyWitness=undefined;this.observed=undefined;this.offered.clear();this.expectedOfferId=undefined;this.admittedOfferId=undefined;this.presented=undefined;this.permits=new WeakMap();if(this.waiting)this.finishOffer(this.waiting,false);
  const pending=this.pendingRequest;if(pending)this.settle(pending,undefined,false);
  this.disposeGesture();try{this.channel.removeEventListener('message',this.receiveMessage)}catch{/* native scope owns retirement */}
 }
}
export function connectNativeTask(win:Window,doc:Document,changed:(edge:NativeTaskTransportEdge,snapshot?:NativeTaskSnapshot)=>void):NativeTaskTransport|undefined{
 try{
  if(doc.URL!==PRIVATE_ENTRY||win.top!==win)return;
  const webview=(win as unknown as {chrome?:{webview?:WebviewChannel}}).chrome?.webview;
  if(!webview||typeof webview.postMessage!=='function'||typeof webview.addEventListener!=='function'||typeof webview.removeEventListener!=='function')return;
  // Only a trusted actual click/keyboard activation in this top document
  // may create a selection permit or post a live task intent. This is not
  // a cryptographic OS gesture proof; physical COM scope is checked separately.
  let trusted=false;let generation=0;const gesture=(event:Event)=>{
   if(!event.isTrusted)return;
   if(event.type==='keydown'&&(!(event instanceof KeyboardEvent)||event.key!=='Enter'||!event.ctrlKey&&!event.metaKey))return;
   const edge=++generation;trusted=true;queueMicrotask(()=>{if(generation===edge)trusted=false})
  };
  doc.addEventListener('click',gesture,true);doc.addEventListener('keydown',gesture,true);
  return new NativeTaskTransport(webview,changed,()=>trusted,()=>{trusted=false;doc.removeEventListener('click',gesture,true);doc.removeEventListener('keydown',gesture,true)})
 }catch{return undefined}
}
