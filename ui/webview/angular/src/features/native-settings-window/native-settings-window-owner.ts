import { InjectionToken,signal } from '@angular/core';
import {matchNativeDefaults,matchNativeProbe,type NativeDefaultsIntent,type NativeProbeIntent} from './native-profile-defaults';
import {matchNativeGlobalBuiltin,type NativeGlobalBuiltinIntent} from './native-global-builtin';
import {matchNativeGlobalRules,type NativeGlobalRulesIntent} from './native-global-rules';
import {decodeNativeAgentSettingsOwnerSnapshot,matchSettingsIntent,type SettingsSnapshot,type SettingsIntent} from '../../../../src/agent-settings-contract.js';

export const NATIVE_SETTINGS_WINDOW_URL='https://litshop.localhost/settings/settings.html';
export type NativeSettingsWindowPhase='waiting'|'reading'|'ready'|'handoff'|'applying'|'refreshing'|'retired'|'unavailable';
type Read=Readonly<{version:1;type:'agent.settings.owner.read';binding:string}>;
type WireIntent=Omit<SettingsIntent,'command'|'scope'>&{command:SettingsIntent['command']|NativeDefaultsIntent['command']|NativeProbeIntent['command']|NativeGlobalBuiltinIntent['command']|NativeGlobalRulesIntent['command']};
type Request=Readonly<{version:1;type:'agent.settings.owner.request';binding:string;intent:WireIntent}>;
interface PhysicalSettingsPort{
 postMessage(message:Read|Request):void;
 addEventListener(type:'message',listener:(event:{data:unknown})=>void):void;
 removeEventListener(type:'message',listener:(event:{data:unknown})=>void):void;
}
const record=(v:unknown):v is Record<string,unknown>=>v!==null&&typeof v==='object'&&!Array.isArray(v);
const exact=(v:Record<string,unknown>,keys:readonly string[]):boolean=>Object.keys(v).length===keys.length&&keys.every(k=>Object.hasOwn(v,k));
const bindingToken=(v:unknown):v is string=>typeof v==='string'&&/^[0-9a-f]{64}$/.test(v)&&/[^0]/.test(v);
const uuid4=(v:unknown):v is string=>typeof v==='string'&&/^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/.test(v);
const revision=(v:unknown):v is number=>typeof v==='number'&&Number.isSafeInteger(v)&&v>0;
const actualActivation=(event:Event):boolean=>event instanceof Event&&event.type==='click'&&event.isTrusted===true;
const nativeCommands=new Set(['add_profile','add_profile_preset','open_mcp_manager','open_mcp_new','open_mcp_row','edit_profile','delete_profile','set_role','apply_profile_defaults','apply_profile_configuration','review_profile_probe','apply_global_builtin','apply_global_rules']);
type Pending=Readonly<{viewId:string;requestId:string;revision:number}> & (
 {kind:'form'}|{kind:'defaults';profileRevision:number}|{kind:'builtin'}|{kind:'rules'}
);
export type NativeDefaultsOutcome='applied'|'rejected'|'uncertain';
export const NATIVE_SETTINGS_WINDOW_OWNER=new InjectionToken<NativeSettingsWindowOwner>('Private native settings physical owner');

/** Presentation-only bridge of one physical settings window. It never
 * invokes BrowserReadHost, changes profile data, approves deletion or
 * claims a native form was saved. Only the native AgentWindow owns those. */
export class NativeSettingsWindowOwner{
 private readonly state=signal<SettingsSnapshot|null>(null);
 private readonly defaultsResult=signal<NativeDefaultsOutcome|null>(null);
 private readonly phaseState=signal<NativeSettingsWindowPhase>('waiting');
 private readonly generation=signal(0);
 private readonly localeState=signal<'zh-CN'|'en-US'>('zh-CN');
 private binding?:string;
 private started=false;
 private disposed=false;
 private readIssued=false;
 private last=0;
 private lastViewId?:string;
 private resumeAllowed=false;
 private pending?:Pending;
 private readonly seenRequests=new Set<string>();
 readonly snapshot=this.state.asReadonly();
 readonly phase=this.phaseState.asReadonly();
 readonly epoch=this.generation.asReadonly();
 readonly locale=this.localeState.asReadonly();
 readonly result=this.defaultsResult.asReadonly();

 private constructor(private readonly port:PhysicalSettingsPort,private readonly currentDocument:()=>boolean,
  private readonly trusted:(event:Event)=>boolean,private readonly detach:()=>void){}
 static prepare(win:Window,doc:Document):NativeSettingsWindowOwner|undefined{
  const currentDocument=()=>doc.URL===NATIVE_SETTINGS_WINDOW_URL&&doc.defaultView===win&&win.top===win;
  try{
   if(!currentDocument())return;
   const port=(win as unknown as {chrome?:{webview?:PhysicalSettingsPort}}).chrome?.webview;
   if(!port||typeof port.postMessage!=='function'||typeof port.addEventListener!=='function'||typeof port.removeEventListener!=='function')return;
   let owner:NativeSettingsWindowOwner|undefined;
   const receive=(event:{data:unknown})=>owner?.receive(event.data);
   owner=new NativeSettingsWindowOwner(port,currentDocument,actualActivation,()=>port.removeEventListener('message',receive));
   // Subscribe before asynchronous Angular bootstrap. The physical host
   // publishes the opaque binding on document readiness, not in URL/DOM.
   port.addEventListener('message',receive);return owner;
  }catch{return;}
 }
 start():void{
  if(this.disposed||this.started||!this.currentDocument())return;
  this.started=true;this.readOnce();
 }
 private readOnce():void{
  if(!this.started||this.disposed||!this.binding||this.readIssued||this.phaseState()!=='waiting'||!this.currentDocument())return;
  this.readIssued=true;this.phaseState.set('reading');
  try{this.port.postMessage({version:1,type:'agent.settings.owner.read',binding:this.binding});}
  catch{this.retire('unavailable');}
 }
 private retire(phase:'retired'|'unavailable'):void{
  this.pending=undefined;this.resumeAllowed=false;this.state.set(null);this.generation.update(n=>n+1);this.phaseState.set(phase);
 }
 /** Only the physical WebView's exact messages reach this subscriber.
  * Different bindings cannot take over an existing document/renderer. */
 private receive(raw:unknown):boolean{
  if(this.disposed||!this.currentDocument()||!record(raw)||raw.version!==1)return false;
  if(raw.type==='agent.settings.owner.ready'&&exact(raw,['version','type','binding'])){
   if(!bindingToken(raw.binding)||this.binding!==undefined||this.phaseState()!=='waiting')return false;
   this.binding=raw.binding;this.readOnce();return true;
  }
  if(!this.binding||raw.binding!==this.binding)return false;
  if(raw.type==='agent.settings.owner.clear'&&exact(raw,['version','type','binding','revision'])&&revision(raw.revision)&&raw.revision>=this.last){
   // If the exact physical owner retires before an Apply receipt, do not
   // invent a definitive failure: the write may have crossed publication.
   if(this.pending?.kind==='defaults'||this.pending?.kind==='builtin'||this.pending?.kind==='rules')this.defaultsResult.set('uncertain');
   this.last=raw.revision;this.retire('retired');return true;
  }
  if(raw.type==='agent.settings.owner.review-ended'&&exact(raw,['version','type','binding','viewId','requestId'])&&
    this.phaseState()==='handoff'&&this.pending?.kind==='form'&&raw.viewId===this.pending.viewId&&raw.requestId===this.pending.requestId){
   // This correlates the exact native round-trip only; it is NOT a save
   // acknowledgement, and no optimistic settings update follows.
   this.retire('retired');this.resumeAllowed=true;return true;
  }
  if(raw.type==='agent.settings.owner.defaults-result'){
   const pending=this.pending;if(this.phaseState()!=='applying'||pending?.kind!=='defaults'||raw.viewId!==pending.viewId||raw.requestId!==pending.requestId)return false;
   const outcome=raw.outcome;
   if(outcome==='applied'){
    if(!exact(raw,['version','type','binding','viewId','requestId','outcome','profileRevision'])||!revision(raw.profileRevision)||raw.profileRevision!==pending.profileRevision+1)return false;
   }else if((outcome!=='rejected'&&outcome!=='uncertain')||!exact(raw,['version','type','binding','viewId','requestId','outcome']))return false;
   this.defaultsResult.set(outcome);this.retire('retired');this.resumeAllowed=true;this.phaseState.set('refreshing');return true;
  }
  if(raw.type==='agent.settings.owner.global-builtin-result'){
   const pending=this.pending,outcome=raw.outcome;
   if(this.phaseState()!=='applying'||pending?.kind!=='builtin'||raw.viewId!==pending.viewId||raw.requestId!==pending.requestId||
      !exact(raw,['version','type','binding','viewId','requestId','outcome'])||!(outcome==='applied'||outcome==='rejected'||outcome==='uncertain'))return false;
   this.defaultsResult.set(outcome);this.retire('retired');this.resumeAllowed=true;this.phaseState.set('refreshing');return true;
  }
  if(raw.type==='agent.settings.owner.global-rules-result'){
   const pending=this.pending,outcome=raw.outcome;
   if(this.phaseState()!=='applying'||pending?.kind!=='rules'||raw.viewId!==pending.viewId||raw.requestId!==pending.requestId||
      !exact(raw,['version','type','binding','viewId','requestId','outcome'])||!(outcome==='applied'||outcome==='rejected'||outcome==='uncertain'))return false;
   this.defaultsResult.set(outcome);this.retire('retired');this.resumeAllowed=true;this.phaseState.set('refreshing');return true;
  }
  if(raw.type!=='agent.settings.owner.snapshot'||!exact(raw,['version','type','binding','snapshot'])||!(this.phaseState()==='reading'||(this.phaseState()==='retired'||this.phaseState()==='refreshing')&&this.resumeAllowed))return false;
  // Late snapshots from the consumed view cannot disarm readiness for
  // the promised fresh higher-revision host snapshot.
  if(record(raw.snapshot)&&revision(raw.snapshot.revision)&&raw.snapshot.revision<=this.last)return false;
  const next=decodeNativeAgentSettingsOwnerSnapshot(raw.snapshot);
  if(!next||!uuid4(next.viewId)||next.viewId===this.lastViewId||next.revision<=this.last){this.retire('unavailable');return false;}
  this.last=next.revision;this.lastViewId=next.viewId;this.resumeAllowed=false;this.localeState.set(next.locale);this.state.set(next);this.phaseState.set('ready');return true;
 }
 request(raw:SettingsIntent|NativeDefaultsIntent|NativeProbeIntent|NativeGlobalBuiltinIntent|NativeGlobalRulesIntent,activation:Event,shownEpoch:number):boolean{
  const current=this.state(),binding=this.binding;
  if(this.disposed||!this.currentDocument()||!this.trusted(activation)||!binding||!current||this.phaseState()!=='ready'||this.pending||shownEpoch!==this.epoch()||!uuid4(raw?.requestId)||this.seenRequests.has(raw.requestId)||this.seenRequests.size>=256)return false;
  const defaults=matchNativeDefaults(current,raw);
  const command=defaults??matchNativeGlobalBuiltin(current,raw)??matchNativeGlobalRules(current,raw)??matchNativeProbe(current,raw)??matchSettingsIntent(current,raw,true,true);
  if(!command||!nativeCommands.has(command.kind)||(command.kind==='add_profile'||command.kind==='add_profile_preset')&&(current.profiles?.length??64)>=64)return false;
  // Only the closed native form request or bounded local budget/roles
  // draft. No provider config, path, event, scope or save authority travels.
  const intent:WireIntent={version:1,type:'agent.settings.review',viewId:current.viewId,expectedRevision:current.revision,requestId:raw.requestId,command:{...command}};
  this.seenRequests.add(intent.requestId);
  this.defaultsResult.set(null);
  const base={viewId:intent.viewId,revision:intent.expectedRevision,requestId:intent.requestId};
  const configuration=command.kind==='apply_profile_defaults'||command.kind==='apply_profile_configuration';
  const builtin=command.kind==='apply_global_builtin';
  const rules=command.kind==='apply_global_rules';
  const direct=configuration||builtin||rules;
  this.pending=configuration?{...base,kind:'defaults',profileRevision:command.profileRevision}:builtin?{...base,kind:'builtin'}:rules?{...base,kind:'rules'}:{...base,kind:'form'};
  this.state.set(null);this.generation.update(n=>n+1);this.phaseState.set(direct?'applying':'handoff');
  try{this.port.postMessage({version:1,type:'agent.settings.owner.request',binding,intent});return true;}
  catch{
   // Delivery is ambiguous: permanently retire the visible request, never
   // retry or offer a different view after the same native handoff.
   if(direct)this.defaultsResult.set('uncertain');
   this.retire('unavailable');return false;
  }
 }
 dispose():void{
  if(this.disposed)return;
  this.disposed=true;this.binding=undefined;this.retire('retired');
  try{this.detach();}catch{/* physical retirement still belongs to host */}
 }
}
export const prepareNativeSettingsWindowOwner=NativeSettingsWindowOwner.prepare;
