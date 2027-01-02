import {InjectionToken,computed,signal} from '@angular/core';
import type {CapabilityProjection} from '../../capability-popover/capability-popover';
import {deriveUsage} from '../../research-composer/composer-store';
import {decodeHostMessage,formatTokens,type ResearchSnapshot} from '../../../../../src/contracts.js';
import {decodeCoordinatorSnapshot,type CoordinatorSnapshot} from '../../../../../src/coordinator-presentation.js';
import type {StandaloneHistory} from '../../../../../src/chat-history-assembly.js';
import {decodeNativeTaskSelection,decodeNativeTaskSnapshot,decodeNativeTaskReceipt,nativeTaskSnapshotAdvances,nativeTaskSnapshotWitness,nativeTaskConfigurationChoice,validNativeTaskInput,type NativeTaskConfigurationKind,type NativeTaskConfiguration,type NativeTaskDisplay,type NativeTaskCapabilityDirectory,type NativeTaskSelection,type NativeTaskSnapshot,type NativeTaskOperation,type NativeTaskActionIntent} from './native-task-port.js';
import {NativeTaskTransport,connectNativeTask,type NativeTaskTransportEdge,type NativeTaskSelectionHint} from './native-task-transport.js';

export interface TaskReadFenceHost{bindNativeTaskReadFence(fence:()=>((offerId:string|undefined)=>void)|undefined):()=>void}
type Locale='zh-CN'|'en-US';
interface LocalScope {readonly epoch:number;readonly actor:string}
interface ActionScope extends LocalScope{readonly selection:NativeTaskSelection;readonly revision:number}
interface SelectionState {readonly selection:NativeTaskSelection;readonly binding:object;readonly local:LocalScope;readonly inputSeen:boolean;readonly physicalEpoch:number;readonly current:()=>boolean}
interface Draft{readonly text:string;readonly edit:number}
interface ActionPending{readonly state:SelectionState;readonly revision:number;readonly operation:NativeTaskOperation;readonly draft:Draft}
export type NativeTaskRefreshReason='ready'|'refresh'|'poll';
export type NativeTaskRefresh=(reason:NativeTaskRefreshReason)=>void;
const same=(a:NativeTaskSelection|undefined,b:NativeTaskSelection|undefined)=>JSON.stringify(a)===JSON.stringify(b);
const actor=(s:NativeTaskSelection|NativeTaskSelectionHint)=>s.kind==='independent'?'chat/'+s.chatId:s.kind+'/'+s.projectId+'/'+s.generation+'/'+(s.kind==='task'?s.taskId:s.conversationId);
const sameLocal=(a:LocalScope,b:LocalScope)=>a.epoch===b.epoch&&a.actor===b.actor;
const l=(locale:Locale,zh:string,en:string)=>locale==='en-US'?en:zh;
const empty:Draft={text:'',edit:0};
export const NATIVE_TASK_OWNER=new InjectionToken<NativeTaskOwnerService>('Private native workbench task owner');

// These witnesses are derived from the existing host-decoded retained read
// data, not from a model profile, guessed session or raw task title.
export function nativeTaskSelectionFromResearch(raw:ResearchSnapshot):NativeTaskSelection|undefined{
 const m=decodeHostMessage({version:1,type:'research.snapshot',snapshot:raw});if(!m||m.type!=='research.snapshot')return;
 const s=m.snapshot,p=s.progress;if(p?.selection!=='task'||p.transcriptAvailable!==false)return;
 return decodeNativeTaskSelection({kind:'task',projectId:s.projectId,generation:p.projectGeneration,viewRevision:s.revision,taskId:s.taskId,taskRevision:p.taskRevision});
}
export function nativeTaskSelectionFromCoordinator(raw:CoordinatorSnapshot):NativeTaskSelection|undefined{
 const c=decodeCoordinatorSnapshot(raw);if(!c?.main)return;
 return decodeNativeTaskSelection({kind:'coordinator',projectId:c.projectId,generation:c.generation,viewRevision:c.viewRevision,conversationId:c.main.conversationId,mainRevision:c.main.revision});
}
export function nativeTaskSelectionFromChat(history:StandaloneHistory):NativeTaskSelection|undefined{
 // StandaloneHistory is the owner's validated assembled history; the
 // physical offer still independently binds its identity and revision.
 return decodeNativeTaskSelection({kind:'independent',chatId:history.summary.id,catalogRevision:history.summary.revision});
}

/** Display-only projection of the exact private live actor. Do not convert
 * telemetry into an ACP policy, model selector, quota or capability grant. */
function nativeDisplay(display:NativeTaskDisplay|undefined,retained:ResearchSnapshot|undefined,locale:Locale,configuration?:NativeTaskConfiguration){
 const en=locale==='en-US',choose=(zh:string,english:string)=>l(locale,zh,english);
 const archived=deriveUsage(retained,false,en);
 const model=configuration?.groups.find(g=>g.kind==='model')?.currentLabel??display?.model??'—',thinking=configuration?.groups.find(g=>g.kind==='thinking')?.currentLabel??display?.thinking??'—';
 const caps=display?.capabilities;
 const capabilities=caps?[{name:choose('文本','Text'),supported:caps.text},{name:choose('图片','Image'),supported:caps.image},{name:choose('文档','Embedded documents'),supported:caps.embeddedResource},{name:choose('语音','Audio'),supported:caps.audio}]:[];
 // A true model modality is not permission to attach, start the mic, or call any tool.
 const modelDetails=[choose('模型','Model')+' '+model,...capabilities.map(c=>c.name+'：'+(c.supported?choose('支持','Supported'):choose('不支持','Not supported')))].join('\n');
 const thinkingDetails=choose('思考','Thinking')+' '+thinking;
 const cacheWarning=display?.cacheWarning===true?choose('模型配置已变化，下一轮可能无法复用缓存','Model configuration changed; next turn may not reuse the cache'):undefined;
 if(!display)return {model,thinking,modelDetails,thinkingDetails,cacheWarning,usage:{...archived,summary:archived.summary.replace(en?'Speed ':'速度 ',en?'Avg speed ':'平均速度 ')}};
 const context=display.context,ratio=context?Math.max(0,Math.min(100,context.used/context.size*100)):null;
 const rows=[{label:choose('工具','Tools'),value:context?.tools},{label:choose('对话','Conversation'),value:context?.conversation},{label:choose('系统提示词','System prompt'),value:context?.systemPrompt},{label:'MCP',value:context?.mcp}];
 if(context?.unclassified!==undefined)rows.push({label:choose('其他','Other'),value:context.unclassified});
 const summary=choose('轮次 ','Turns ')+(display.rounds??'—')+' · '+choose('工具 ','Tools ')+(display.toolCalls??'—')+' · '+choose('平均速度 ','Avg speed ')+(display.averageWallTps===undefined?'—':display.averageWallTps.toFixed(2))+' TPS';
 return {model,thinking,modelDetails,thinkingDetails,cacheWarning,usage:{summary,
  detail:choose('实际会话轮次与工具计数；平均速度为上次完成轮次的平均值','Observed session counts; average speed is the last completed turn wall-time rate'),
  quota:'—%',balance:'—',ratio,contextTotal:context?formatTokens(context.used)+' / '+formatTokens(context.size):'— / —',
  contextRows:rows.map(row=>({label:row.label,text:row.value===undefined?'—':formatTokens(row.value)}))}};
}
/** Reactive presentation of the actual private task transport. It deliberately
 * does not synthesize a NativeResearchView or NativeIndependentView from the
 * smaller nativeOwner projection. Display archived research/chat history
 * from the separate exact read owner; this service supplies live controls only. */
export class NativeTaskOwnerService{
 private artifactReadRefreshing=false;
 private artifactFence?:{pending:()=>boolean;retire:()=>void;suspendForRead:()=>void};
 bindArtifactFence(f:{pending:()=>boolean;retire:()=>void;suspendForRead:()=>void}):()=>void{if(this.destroyed||this.artifactFence)throw Error("Artifact fence unavailable");this.artifactFence=f;return()=>{if(this.artifactFence===f)this.artifactFence=undefined;};}
 currentArtifactSelection():NativeTaskSelection|undefined{const s=this.selection(),p=this.snapshot();return s&&p?.projection.kind==='running_task'&&this.bindingCurrent(s)&&same(p.selection,s.selection)?s.selection:undefined;}
 private readonly selection=signal<SelectionState|null>(null);
 private readonly snapshot=signal<NativeTaskSnapshot|null>(null);
 private readonly drafts=signal<ReadonlyMap<string,Draft>>(new Map());
 private readonly uncertain=signal<ReadonlySet<string>>(new Set());
 private readonly pendingAction=signal<ActionPending|null>(null);
 private readonly selecting=signal(false);
 private readonly enabled=signal(false);
 private readonly locale=signal<Locale>('zh-CN');
 private readonly retainedResearch=signal<ResearchSnapshot|undefined>(undefined);
 private readonly usageOpen=signal(false);
 private readonly configOpen=signal<NativeTaskConfigurationKind|null>(null);
 private readonly capabilityPresentation=signal<CapabilityProjection|undefined>(undefined);
 private capabilitySource?:NativeTaskCapabilityDirectory;
 private localEpoch=0;private highest=0;private consumed=0;private observed?:NativeTaskSnapshot;private destroyed=false;private composing=false;
 private poll?:ReturnType<typeof setTimeout>;private readonly releaseFence:()=>void;
 readonly view=computed(()=>{
  const state=this.selection(),snapshot=this.snapshot(),p=snapshot?.projection,loc=this.locale(),d=state?this.drafts().get(state.local.actor)??empty:empty;
  const current=!!state&&this.enabled()&&state.physicalEpoch===this.transport.epoch()&&state.current();
  const busy=this.selecting()||!!this.pendingAction()||this.artifactFence?.pending()===true||!!p&&p.revision<=this.consumed;
  const permitted=current&&!!p&&!busy;
  const local=state?.local??null;
  const candidate=this.retainedResearch(),verified=candidate&&state&&same(nativeTaskSelectionFromResearch(candidate),state.selection)?candidate:undefined;
  // Only the exact currently admitted live snapshot supplies model/usage.
  // Retained historical counts are explicitly not live totals.
  const configuration=current?snapshot?.configuration:undefined;
  const display=nativeDisplay(current?snapshot?.display:undefined,current?verified:undefined,loc,configuration);
  const labels={permission:l(loc,'自动授权','Auto authorize'),context:l(loc,'添加上下文','Add context'),attach:l(loc,'添加附件','Add attachment'),voice:l(loc,'语音输入','Voice input'),usage:l(loc,'上下文与统计','Context and statistics'),model:l(loc,'模型','Model'),thinking:l(loc,'思考','Thinking'),unavailable:l(loc,'当前会话未提供该能力','Not reported for this session'),quota:l(loc,'额度','Quota'),balance:l(loc,'余额','Balance')};
  const capabilityProjection=current&&snapshot?.capabilityDirectory?this.capabilityPresentation():undefined;
  return {locale:loc,...display,modelChoice:permitted?configuration?.groups.find(group=>group.kind==='model'):undefined,
   thinkingChoice:permitted?configuration?.groups.find(group=>group.kind==='thinking'):undefined,configOpen:permitted?this.configOpen():null,capabilityProjection,capabilityScope:capabilityProjection?{owner:capabilityProjection.owner,revision:capabilityProjection.revision}:null,usageOpen:this.usageOpen(),labels,local,scope:state&&p?{...state.local,selection:state.selection,revision:p.revision}:null,
   visible:!!state,readOnly:!state?.inputSeen||!this.enabled()||state.physicalEpoch!==this.transport.epoch(),draft:d.text,busy,canConnect:permitted&&p!.canConnect,canClose:permitted&&p!.canClose,
   canSend:permitted&&p!.canSend&&validNativeTaskInput(d.text,state!.selection.kind),canStop:permitted&&p!.canStop,
   hint:state&&this.uncertain().has(state.local.actor)?l(loc,'操作结果未确认，请核对记录','Outcome unconfirmed; check history'):busy?l(loc,'等待状态更新','Waiting for status'):!p?l(loc,'当前未连接','Not connected'):p.canSend?l(loc,'Ctrl+Enter 发送','Ctrl+Enter Send'):'',
   sendLabel:p?.canStop?l(loc,'暂停','Pause'):l(loc,'发送','Send'),sendIcon:p?.canStop?'icons/stop.svg':'icons/send.svg',
   sendOperation:p?.canStop?'stop' as const:'send' as const,sendEnabled:permitted&&(p!.canStop||p!.canSend&&validNativeTaskInput(d.text,state!.selection.kind)),
   connectLabel:l(loc,'连接 Agent','Connect Agent'),closeLabel:l(loc,'关闭会话','Close session'),placeholder:l(loc,'输入消息','Enter message')};
 });
 constructor(private readonly transport:NativeTaskTransport,host:TaskReadFenceHost,private readonly refresh:NativeTaskRefresh){
  this.enabled.set(transport.epoch()!==undefined);
  this.releaseFence=host.bindNativeTaskReadFence(()=>{
   if(this.artifactFence?.pending())return;
   const completion=this.transport.beginRead();if(!completion)return;
   // Every noncapability read retires the old exact action view before bytes
   // arrive. Local draft/IME belongs to the retained actor, not a poll head.
   this.artifactReadRefreshing=true;this.invalidateProjection(true);this.stopPoll();return completion;
  });
 }
 setLocale(locale:Locale):void{this.locale.set(locale);}
 setRetainedResearch(raw:ResearchSnapshot|null):void{
  const m=raw&&decodeHostMessage({version:1,type:'research.snapshot',snapshot:raw});
  this.retainedResearch.set(m&&m.type==='research.snapshot'?m.snapshot:undefined);
 }
 toggleUsage(expected:LocalScope):void{if(this.selection()&&sameLocal(this.selection()!.local,expected)){this.closeConfiguration();this.usageOpen.update(v=>!v);}}
 closeUsage():void{this.usageOpen.set(false);}
 toggleConfiguration(expected:ActionScope|null,kind:NativeTaskConfigurationKind):void{
  if(!this.exact(expected)||!this.snapshot()?.configuration?.groups.some(group=>group.kind===kind))return;
  this.closeUsage();this.configOpen.update(open=>open===kind?null:kind);
 }
 closeConfiguration():void{this.configOpen.set(null);}
 selectConfiguration(expected:ActionScope|null,kind:NativeTaskConfigurationKind,slot:number):Promise<boolean>{
  if(this.configOpen()!==kind)return Promise.resolve(false);
  return this.dispatch(expected,kind==='model'?'choose_model':'choose_thinking',slot);
 }
 epoch():number|undefined{return this.destroyed?undefined:this.transport.epoch();}
 pending():boolean{return !this.destroyed&&(this.transport.pending()||this.selecting()||!!this.pendingAction()||this.artifactFence?.pending()===true);}
 captureSelection(hint:NativeTaskSelectionHint):object|undefined{
  if(this.destroyed)return;
  const permit=this.transport.captureSelection(hint),state=this.selection();
  // A trusted new logical entry retires the prior editable mount before the
  // asynchronous retained read begins. An ordinary refresh keeps its draft.
  if(permit)this.artifactFence?.retire();
  if(permit&&state&&state.local.actor!==actor(hint)){this.stopPoll();this.invalidateProjection();this.selection.set(null);this.newEpoch();}
  return permit;
 }
 private writeDraft(key:string,draft:Draft):void{this.drafts.update(old=>{const next=new Map(old);next.set(key,draft);while(next.size>128){const first=next.keys().next().value as string;if(first===key)break;next.delete(first);}return next;});}
 private setUncertain(key:string,on:boolean):void{this.uncertain.update(old=>{const next=new Set(old);if(on){next.add(key);while(next.size>128){const first=next.values().next().value as string;if(first===key)break;next.delete(first);}}else next.delete(key);return next;});}
 private newEpoch(){this.localEpoch++;this.composing=false;this.usageOpen.set(false);this.closeConfiguration();}
 private bind(selection:NativeTaskSelection,physicalEpoch:number,current:()=>boolean):SelectionState{
  const old=this.selection(),key=actor(selection),sameActor=old?.local.actor===key&&old.physicalEpoch===physicalEpoch;
  if(!sameActor)this.newEpoch();
  const state:SelectionState={selection,binding:{},local:{epoch:this.localEpoch,actor:key},inputSeen:sameActor?old!.inputSeen:false,physicalEpoch,current};
  if(!same(old?.selection,selection)||!sameActor)this.invalidateProjection(sameActor&&this.artifactReadRefreshing);
  this.selection.set(state);return state;
 }
 private clearCapabilityPresentation():void{this.capabilitySource=undefined;this.capabilityPresentation.set(undefined);}
 private updateCapabilityPresentation(directory:NativeTaskCapabilityDirectory|undefined):void{
  if(!directory){this.clearCapabilityPresentation();return;}
  const prior=this.capabilityPresentation();
  if(prior&&this.capabilitySource?.revision===directory.revision&&this.capabilitySource?.observation===directory.observation)return;
  this.capabilitySource=directory;
  // Local presentation revision, not an executable token. The physical
  // owner/selection/action and directory observation were already checked.
  this.capabilityPresentation.set({owner:prior?.owner??{},revision:(prior?.revision??0)+1,rows:directory.rows});
 }
 private invalidateProjection(soft=false):void{if(soft)this.artifactFence?.suspendForRead();else{this.artifactReadRefreshing=false;this.artifactFence?.retire();}this.snapshot.set(null);this.clearCapabilityPresentation();this.closeConfiguration();}
 /** The caller may retire the entire selected lane before changing mode. No
  * physical request in flight is discarded or retried by this operation. */
 unbind():boolean{
  if(this.destroyed||this.pending()||!this.transport.invalidateSelection())return false;
  this.stopPoll();this.invalidateProjection();this.selection.set(null);this.newEpoch();return true;
 }
 onTransportEdge(edge:NativeTaskTransportEdge,value?:NativeTaskSnapshot):void{
  if(this.destroyed)return;
  if(edge==='snapshot'&&value){this.accept(value);return;}
  if(edge==='withdraw'){
   // A select request can legitimately receive physical withdraw before its
   // exact select snapshot. Rights already absent; retain that admission.
   this.invalidateProjection(this.artifactReadRefreshing);this.stopPoll();return;
  }
  if(edge==='ready'||edge==='clear'){
   this.invalidateProjection();this.observed=undefined;this.stopPoll();this.selecting.set(false);this.newEpoch();this.enabled.set(edge==='ready');
   this.selection.set(null);
   if(edge==='ready')this.refresh('ready');
  }else if(edge==='refresh'){this.artifactReadRefreshing=true;this.invalidateProjection(true);this.stopPoll();this.refresh('refresh');}
 }
 /** After the exact successful final history/handoff read, bind its real
  * public coordinates (only). A trusted original gesture permit authorizes
  * one explicit select; periodic refresh never manufactures one. */
 async presentVerified(physicalEpoch:number|undefined,raw:NativeTaskSelection,permit:object|undefined,current:()=>boolean):Promise<boolean>{
  const selection=decodeNativeTaskSelection(raw);
  if(this.destroyed||physicalEpoch===undefined||physicalEpoch!==this.epoch()||!selection||this.pending()||!current())return false;
  const state=this.bind(selection,physicalEpoch,current);
  const armed=await this.transport.present(physicalEpoch,selection,permit);
  if(!this.bindingCurrent(state))return false;
  if(!armed)return !!this.snapshot();
  this.selecting.set(true);this.invalidateProjection();
  let value:unknown;try{value=await this.transport.select({version:1,type:'nativeOwner.select',selection});}catch{/* no guessed state */}
  if(!this.bindingCurrent(state))return false;
  this.selecting.set(false);
  return this.accept(value);
 }
 private bindingCurrent(state:SelectionState):boolean{return !this.destroyed&&this.enabled()&&this.selection()?.binding===state.binding&&state.physicalEpoch===this.epoch()&&state.current();}
 private accept(raw:unknown):boolean{
  const state=this.selection(),next=decodeNativeTaskSnapshot(raw);
  if(!state||!next||!this.bindingCurrent(state)||!same(next.selection,state.selection)||next.projection.revision<=this.consumed||next.projection.revision<this.highest)return false;
  const sameActionRevision=next.projection.revision===this.highest;
  if((sameActionRevision&&!this.snapshot())||!nativeTaskSnapshotAdvances(this.observed,next))return false;
  if(sameActionRevision&&JSON.stringify(this.snapshot())===JSON.stringify(next))return true;
  this.artifactReadRefreshing=false;if(next.projection.kind!=='running_task')this.artifactFence?.retire();
  this.highest=next.projection.revision;this.observed=nativeTaskSnapshotWitness(this.observed,next);this.snapshot.set(next);this.updateCapabilityPresentation(next.capabilityDirectory);
  // The same logical input remains mounted through its later read revisions.
  // Do not replace SelectionState while the transport awaits select receipt.
  if(!state.inputSeen)this.selection.set({...state,inputSeen:true});
  if(!sameActionRevision){this.closeConfiguration();this.stopPoll();if(next.projection.canStop)this.schedulePoll();}
  return true;
 }
 private local(expected:LocalScope|null):SelectionState|null{
  const state=this.selection();
  return !this.destroyed&&this.enabled()&&state&&expected&&sameLocal(state.local,expected)&&state.physicalEpoch===this.epoch()&&state.inputSeen?state:null;
 }
 edit(expected:LocalScope|null,text:string):void{const a=this.local(expected);if(!a)return;const d=this.drafts().get(a.local.actor)??empty;if(d.text!==text)this.writeDraft(a.local.actor,{text,edit:d.edit+1});}
 composition(expected:LocalScope|null,active:boolean):void{if(this.local(expected))this.composing=active;}
 private exact(expected:ActionScope|null):{state:SelectionState;projection:NativeTaskSnapshot['projection']}|undefined{
  const state=this.selection(),p=this.snapshot()?.projection;
  if(!state||!p||!expected||!this.bindingCurrent(state)||!sameLocal(state.local,expected)||!same(expected.selection,state.selection)||expected.revision!==p.revision||p.revision<=this.consumed||this.pending())return;
  return {state,projection:p};
 }
 /** Invoke synchronously from the actual click/keyboard event; the exact
  * transport itself verifies trusted top-document gesture before posting. */
 async dispatch(expected:ActionScope|null,operation:NativeTaskOperation,choice?:number):Promise<boolean>{
  const current=this.exact(expected);if(!current)return false;
  const {state,projection:p}=current,draft=this.drafts().get(state.local.actor)??empty;
  let intent:NativeTaskActionIntent;
  if(operation==='send'&&choice===undefined&&p.canSend&&!this.composing&&validNativeTaskInput(draft.text,state.selection.kind))intent={version:1,type:'nativeOwner.intent',revision:p.revision,operation,text:draft.text};
  else if(choice===undefined&&(operation==='connect'&&p.canConnect||operation==='stop'&&p.canStop||operation==='close'&&p.canClose))intent={version:1,type:'nativeOwner.intent',revision:p.revision,operation};
  else if((operation==='choose_model'||operation==='choose_thinking')&&this.configOpen()===(operation==='choose_model'?'model':'thinking')&&choice!==undefined&&nativeTaskConfigurationChoice(this.snapshot()??undefined,operation,choice))
   intent={version:1,type:'nativeOwner.intent',revision:p.revision,operation,choice};
  else return false;
  const ticket:ActionPending={state,revision:p.revision,operation,draft};
  this.consumed=p.revision;this.pendingAction.set(ticket);this.closeConfiguration();this.stopPoll();
  let result:unknown;try{result=await this.transport.action(intent);}catch{/* uncertain delivery, no replay */}
  if(this.destroyed||this.pendingAction()!==ticket)return false;this.pendingAction.set(null);
  const receipt=decodeNativeTaskReceipt(result),wanted=operation==='send'?'prompt_admitted':operation==='connect'?'review_opened':'requested';
  const admitted=receipt?.revision===p.revision&&receipt.outcome===wanted;
  // Completion of an old actor operation cannot mutate new actor input.
  // An exact admission may clear its own unchanged stored draft only.
  if(admitted&&operation==='send'){
   const latest=this.drafts().get(state.local.actor);
   if(latest&&latest.edit===draft.edit&&latest.text===draft.text)this.writeDraft(state.local.actor,{text:'',edit:draft.edit+1});
  }
  this.setUncertain(state.local.actor,!admitted);return admitted;
 }
 shortcut(expected:ActionScope|null,event:KeyboardEvent){
  if(event.key!=='Enter'||!(event.ctrlKey||event.metaKey)||event.isComposing||event.keyCode===229||this.composing)return;
  event.preventDefault();void this.dispatch(expected,'send');
 }
 private stopPoll(){if(this.poll!==undefined)clearTimeout(this.poll);this.poll=undefined;}
 private schedulePoll(){this.stopPoll();this.poll=setTimeout(()=>{this.poll=undefined;if(!this.destroyed&&this.transport.running())this.refresh('poll');},2000);}
 dispose():void{
  if(this.destroyed)return;this.destroyed=true;this.stopPoll();this.releaseFence();this.transport.dispose();this.newEpoch();this.enabled.set(false);
  this.selection.set(null);this.invalidateProjection();this.observed=undefined;this.drafts.set(new Map());this.uncertain.set(new Set());this.pendingAction.set(null);this.selecting.set(false);
 }
}
export interface PreparedNativeTaskOwner{
 attach(host:TaskReadFenceHost,refresh:NativeTaskRefresh):NativeTaskOwnerService|undefined;
 dispose():void;
}
/** Install the exact private-origin physical listener synchronously before
 * asynchronous Angular bootstrap. Before DI attachment retain only the last
 * observed ready/clear edge; do not replay an offer, snapshot or receipt.
 * The underlying transport owns the physical event epoch and all admission.
 * Any pre-attachment projection/offer is explicitly invalidated because no
 * final retained read has yet been issued by this mounted owner. */
export function preparePrivateNativeTaskOwner(win:Window,doc:Document):PreparedNativeTaskOwner|undefined{
 let owner:NativeTaskOwnerService|undefined,edge:'ready'|'clear'|undefined,attached=false,disposed=false;
 const transport=connectNativeTask(win,doc,(event,snapshot)=>{
  if(owner){owner.onTransportEdge(event,snapshot);return;}
  if(event==='ready'||event==='clear')edge=event;
 });
 if(!transport)return;
 return {
  attach(host,refresh){
   if(attached||disposed||!transport.invalidateSelection())return;
   attached=true;
   try{
    owner=new NativeTaskOwnerService(transport,host,refresh);
    const actual=edge;edge=undefined;if(actual)owner.onTransportEdge(actual);
    return owner;
   }catch{disposed=true;transport.dispose();return;}
  },
  dispose(){if(disposed)return;disposed=true;edge=undefined;if(owner)owner.dispose();else transport.dispose();},
 };
}
/** Compatible synchronous single-call setup when the read owner already
 * exists. Production async bootstrap should use the prepared binding. */
export function connectPrivateNativeTaskOwner(win:Window,doc:Document,host:TaskReadFenceHost,refresh:NativeTaskRefresh):NativeTaskOwnerService|undefined{
 const prepared=preparePrivateNativeTaskOwner(win,doc);return prepared?.attach(host,refresh);
}
