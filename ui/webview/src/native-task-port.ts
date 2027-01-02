// Private, host-injected native task control. Ordinary browser/VS Code
// read adapters never construct this port. Selection values are the existing
// PUBLIC retained-read identifiers, not native root/path/session authority.
// The actual STA host must independently bind the same physical read receipt.
import {isReservedNewTaskCommand} from './native-research-contract.js';

export type NativeTaskSelection=
 | {kind:'task';projectId:string;generation:string;viewRevision:number;taskId:string;taskRevision:string}
 | {kind:'coordinator';projectId:string;generation:string;viewRevision:number;conversationId:string;mainRevision:string}
 | {kind:'independent';chatId:string;catalogRevision:string};
export type NativeTaskOperation='connect'|'send'|'stop'|'close'|'choose_model'|'choose_thinking';
export type NativeTaskActionIntent={version:1;type:'nativeOwner.intent';revision:number;operation:'send';text:string}|{version:1;type:'nativeOwner.intent';revision:number;operation:'connect'|'stop'|'close'}|{version:1;type:'nativeOwner.intent';revision:number;operation:'choose_model'|'choose_thinking';choice:number};
export interface NativeTaskSelectIntent {version:1;type:'nativeOwner.select';selection:NativeTaskSelection}
export type NativeTaskKind='coordinator'|'manual'|'pending_task'|'running_task'|'independent';
export interface NativeTaskProjection{
 revision:number;kind:NativeTaskKind;
 canConnect:boolean;canSend:boolean;canStop:boolean;canClose:boolean;canReviewTask:false;canCancelTask:false;
}
export interface NativeTaskDisplayContext {
 used:number;size:number;tools?:number;conversation?:number;systemPrompt?:number;mcp?:number;unclassified?:number;
}
export interface NativeTaskDisplayCapabilities {text:boolean;image:boolean;embeddedResource:boolean;audio:boolean}
export interface NativeTaskDisplay {
 /** Same exact action observation; runtimeRevision is display-only. */
 revision:number;runtimeRevision:string;model?:string;thinking?:string;context?:NativeTaskDisplayContext;
 rounds?:number;toolCalls?:number;averageWallTps?:number;capabilities?:NativeTaskDisplayCapabilities;cacheWarning?:boolean;
}
export type NativeTaskCapabilityKind='mcp'|'subagent'|'skill'|'workflow';
export interface NativeTaskCapabilityRow {kind:NativeTaskCapabilityKind;title:string;description:string;loaded:boolean}
export interface NativeTaskCapabilityDirectory {revision:number;observation:number;rows:readonly NativeTaskCapabilityRow[]}
export type NativeTaskConfigurationKind='model'|'thinking';
export interface NativeTaskConfigChoice{slot:number;label:string;selected:boolean}
export interface NativeTaskConfigGroup{kind:NativeTaskConfigurationKind;currentLabel:string;choices:readonly NativeTaskConfigChoice[]}
export interface NativeTaskConfiguration{revision:number;groups:readonly NativeTaskConfigGroup[]}
export interface NativeTaskSnapshot{version:1;type:'nativeOwner.snapshot';selection:NativeTaskSelection;projection:NativeTaskProjection;display?:NativeTaskDisplay;capabilityDirectory?:NativeTaskCapabilityDirectory;configuration?:NativeTaskConfiguration}
export interface NativeTaskReceipt{revision:number;outcome:'prompt_admitted'|'requested'|'review_opened'|'unknown'}
/** No transport implementation/default fetch/global message listener here.
 * Only a real physical owner can inject this specific closed port. */
export interface NativeTaskPort {
 select(intent:NativeTaskSelectIntent):Promise<unknown>;
 action(intent:NativeTaskActionIntent):Promise<unknown>;
}
const obj=(x:unknown):x is Record<string,unknown>=>!!x&&typeof x==='object'&&!Array.isArray(x);
const keys=(x:Record<string,unknown>,required:readonly string[])=>required.every(k=>Object.hasOwn(x,k))&&Object.keys(x).length===required.length;
const fields=(x:Record<string,unknown>,required:readonly string[],optional:readonly string[])=>required.every(k=>Object.hasOwn(x,k))&&Object.keys(x).every(k=>required.includes(k)||optional.includes(k));
const count=(x:unknown):x is number=>typeof x==='number'&&Number.isSafeInteger(x)&&x>=0;
const runtimeRevision=(x:unknown):x is string=>typeof x==='string'&&/^(?:0|[1-9][0-9]{0,19})$/.test(x)&&BigInt(x)<=18446744073709551615n;
const label=(x:unknown):x is string=>typeof x==='string'&&x.length>0&&x===x.trim()&&new TextEncoder().encode(x).length<=96&&
 /^[\p{Alphabetic}\p{Number} _().+,%·-]+$/u.test(x)&&!/(?:sk[-_]|aiza|ghp_|gho_|github_pat_)/i.test(x)&&!(x.length>=32&&/^[0-9a-f-]+$/i.test(x));
const revision=(x:unknown):x is number=>typeof x==='number'&&Number.isSafeInteger(x)&&x>0;
const decimal=(x:unknown):x is string=>typeof x==='string'&&/^[1-9][0-9]{0,19}$/.test(x)&&BigInt(x)<=18446744073709551615n;
const uuid=(x:unknown):x is string=>typeof x==='string'&&x!=='00000000-0000-0000-0000-000000000000'&&/^[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}$/.test(x);
export function decodeNativeTaskSelection(raw:unknown):NativeTaskSelection|undefined{
 if(!obj(raw))return;
 if(raw.kind==='independent'&&keys(raw,['kind','chatId','catalogRevision'])&&uuid(raw.chatId)&&decimal(raw.catalogRevision))
  return {kind:'independent',chatId:raw.chatId,catalogRevision:raw.catalogRevision};
 if(!uuid(raw.projectId)||!decimal(raw.generation)||!revision(raw.viewRevision))return;
 const base={projectId:raw.projectId,generation:raw.generation,viewRevision:raw.viewRevision};
 if(raw.kind==='task'&&keys(raw,['kind','projectId','generation','viewRevision','taskId','taskRevision'])&&uuid(raw.taskId)&&raw.taskId!==raw.projectId&&decimal(raw.taskRevision))
  return {kind:'task',...base,taskId:raw.taskId,taskRevision:raw.taskRevision};
 if(raw.kind==='coordinator'&&keys(raw,['kind','projectId','generation','viewRevision','conversationId','mainRevision'])&&uuid(raw.conversationId)&&raw.conversationId!==raw.projectId&&decimal(raw.mainRevision))
  return {kind:'coordinator',...base,conversationId:raw.conversationId,mainRevision:raw.mainRevision};
}
const same=(a:NativeTaskSelection|undefined,b:NativeTaskSelection|undefined)=>JSON.stringify(a)===JSON.stringify(b);
const actorKey=(s:NativeTaskSelection)=>s.kind==='independent'?'chat/'+s.chatId:s.kind+'/'+s.projectId+'/'+s.generation+'/'+(s.kind==='task'?s.taskId:s.conversationId);
/** Mirror the exact serde display contract. Optional keys are absent, never
 * null/raw profile IDs/paths/model credentials. Over-window usage is real and
 * allowed; the ring, not the underlying count, clamps to 100%. */
function decodeDisplayContext(raw:unknown):NativeTaskDisplayContext|undefined {
 const breakdown=['tools','conversation','systemPrompt','mcp','unclassified'] as const;
 if(!obj(raw)||!fields(raw,['used','size'],breakdown)||!count(raw.used)||!revision(raw.size))return;
 const out:NativeTaskDisplayContext={used:raw.used,size:raw.size};
 const present=breakdown.filter(k=>Object.hasOwn(raw,k));
 if(present.length){
  if(!present.includes('unclassified')||present.length<2||!present.every(k=>count(raw[k])))return;
  if(present.reduce((sum,k)=>sum+BigInt(raw[k] as number),0n)!==BigInt(raw.used))return;
  for(const k of present)out[k]=raw[k] as number;
 }
 return out;
}
export function decodeNativeTaskDisplay(raw:unknown,actionRevision:number):NativeTaskDisplay|undefined {
 if(!obj(raw)||!fields(raw,['revision','runtimeRevision'],['model','thinking','context','rounds','toolCalls','averageWallTps','capabilities','cacheWarning'])||
  !revision(raw.revision)||raw.revision!==actionRevision||!runtimeRevision(raw.runtimeRevision))return;
 const display:NativeTaskDisplay={revision:raw.revision,runtimeRevision:raw.runtimeRevision};
 for(const k of ['model','thinking'] as const)if(Object.hasOwn(raw,k)){if(!label(raw[k]))return;display[k]=raw[k];}
 for(const k of ['rounds','toolCalls'] as const)if(Object.hasOwn(raw,k)){if(!count(raw[k]))return;display[k]=raw[k];}
 if(Object.hasOwn(raw,'averageWallTps')){const rate=raw.averageWallTps;if(typeof rate!=='number'||!Number.isFinite(rate)||rate<0||rate>Number.MAX_SAFE_INTEGER)return;display.averageWallTps=rate;}
 if(Object.hasOwn(raw,'context')){const ctx=decodeDisplayContext(raw.context);if(!ctx)return;display.context=ctx;}
 if(Object.hasOwn(raw,'capabilities')){
  const caps=raw.capabilities;
  if(!obj(caps)||!keys(caps,['text','image','embeddedResource','audio'])||typeof caps.text!=='boolean'||typeof caps.image!=='boolean'||typeof caps.embeddedResource!=='boolean'||typeof caps.audio!=='boolean')return;
  display.capabilities={text:caps.text,image:caps.image,embeddedResource:caps.embeddedResource,audio:caps.audio};
 }
 if(Object.hasOwn(raw,'cacheWarning')){if(typeof raw.cacheWarning!=='boolean')return;display.cacheWarning=raw.cacheWarning;}
 return display;
}
// Independent display directory. All strings are rendered as literal text;
// no profile ID, raw alias, path, permission, schema or executable action.
const capabilityText=(s:unknown):s is string=>{
 if(typeof s!=='string'||!s||s!==s.trim()||new TextEncoder().encode(s).length>1024||/[\p{Cc}\uD800-\uDFFF\u00ad\u034f\u061c\u180e\u200b-\u200f\u202a-\u202e\u2060-\u206f\ufeff\u{e0000}-\u{e007f}]/u.test(s))return false;
 const lower=s.toLowerCase();
 if(['file:','~/','~\\','$home','${home}','$userprofile','${userprofile}','%userprofile%','%appdata%','%localappdata%','http://localhost','https://localhost','http://127.0.0.1','https://127.0.0.1','http://[::1]','https://[::1]'].some(p=>lower.includes(p)))return false;
 if(s.split(/[\s"'`()[\]{}=,;：，（ ）]/u).some(t=>t.length>1&&(t.startsWith('/')||t.startsWith('\\')||/^[a-z]:[\\/]/i.test(t))))return false;
 return !lower.split(/[^a-z0-9_-]/).some(t=>[['sk-proj-',24],['sk-',20],['sk_',20],['aiza',20],['ghp_',30],['gho_',30],['github_pat_',30],['xoxb-',20],['akia',16]].some(([p,n])=>t.startsWith(p as string)&&t.length-(p as string).length>=(n as number)));
};
export function decodeNativeTaskCapabilityDirectory(raw:unknown,actionRevision:number):NativeTaskCapabilityDirectory|undefined{
 if(!obj(raw)||!keys(raw,['revision','observation','rows'])||!revision(raw.revision)||raw.revision!==actionRevision||!revision(raw.observation)||!Array.isArray(raw.rows)||raw.rows.length>1152)return;
 const rows:NativeTaskCapabilityRow[]=[];let bytes=0;const utf8=new TextEncoder();
 for(const row of raw.rows){
  if(!obj(row)||!keys(row,['kind','title','description','loaded'])||row.kind!=='mcp'&&row.kind!=='subagent'&&row.kind!=='skill'&&row.kind!=='workflow'||!capabilityText(row.title)||!capabilityText(row.description)||typeof row.loaded!=='boolean')return;
  bytes+=utf8.encode(row.title).length+utf8.encode(row.description).length;if(bytes>128*1024)return;
  rows.push({kind:row.kind,title:row.title,description:row.description,loaded:row.loaded});
 }
 return {revision:raw.revision,observation:raw.observation,rows};
}
/** Exact independent-only choices. Slot values only refer to one current
 * owner action projection. Raw model/profile/option/credential IDs are never
 * part of a renderer action or displayed current configuration. */
export function decodeNativeTaskConfiguration(raw:unknown,actionRevision:number):NativeTaskConfiguration|undefined{
 if(!obj(raw)||!keys(raw,['revision','groups'])||!revision(raw.revision)||raw.revision!==actionRevision||!Array.isArray(raw.groups)||!raw.groups.length||raw.groups.length>2)return;
 const groups:NativeTaskConfigGroup[]=[];let prior=-1;
 for(const group of raw.groups){
  if(!obj(group)||!keys(group,['kind','currentLabel','choices'])||(group.kind!=='model'&&group.kind!=='thinking')||!label(group.currentLabel)||!Array.isArray(group.choices)||group.choices.length<2||group.choices.length>64)return;
  const rank=group.kind==='model'?0:1;if(rank<=prior)return;prior=rank;
  const labels=new Set<string>(),choices:NativeTaskConfigChoice[]=[];let selected=0;
  for(const [i,choice] of group.choices.entries()){
   if(!obj(choice)||!keys(choice,['slot','label','selected'])||choice.slot!==i+1||!label(choice.label)||labels.has(choice.label)||typeof choice.selected!=='boolean')return;
   labels.add(choice.label);
   if(choice.selected){selected++;if(choice.label!==group.currentLabel)return;}
   choices.push({slot:choice.slot,label:choice.label,selected:choice.selected});
  }
  if(selected!==1)return;
  groups.push({kind:group.kind,currentLabel:group.currentLabel,choices});
 }
 return {revision:raw.revision,groups};
}
export function nativeTaskConfigurationChoice(snapshot:NativeTaskSnapshot|undefined,operation:NativeTaskOperation,slot:unknown):boolean{
 if(!snapshot||snapshot.selection.kind!=='independent'||snapshot.projection.kind!=='independent'||snapshot.projection.canConnect||snapshot.projection.canStop||
  !snapshot.projection.canClose||snapshot.configuration?.revision!==snapshot.projection.revision||!revision(slot))return false;
 const kind=operation==='choose_model'?'model':operation==='choose_thinking'?'thinking':undefined;
 return !!kind&&snapshot.configuration.groups.some(group=>group.kind===kind&&group.choices.some(choice=>choice.slot===slot&&!choice.selected));
}
/** Within the same admitted action revision only display telemetry may
 * advance, and only for unchanged selection/action rights. The runtime
 * revision is monotonic *within that observation*, exactly as Rust's host
 * gate; a strictly newer action revision may be a reconnected runtime.
 * Callers still own independent consumed-revision + physical offer fences. */
export function nativeTaskSnapshotAdvances(previous:NativeTaskSnapshot|undefined,next:NativeTaskSnapshot):boolean {
 if(!previous)return true;
 const old=previous.projection.revision,rev=next.projection.revision;
 if(rev!==old)return rev>old;
 if(!same(previous.selection,next.selection)||JSON.stringify(previous.projection)!==JSON.stringify(next.projection)||JSON.stringify(previous.configuration)!==JSON.stringify(next.configuration))return false;
 const before=previous.display,after=next.display;
 if(before&&after){
  const priorRuntime=BigInt(before.runtimeRevision),runtime=BigInt(after.runtimeRevision);
  if(runtime<priorRuntime||runtime===priorRuntime&&JSON.stringify(before)!==JSON.stringify(after))return false;
 }
 const priorDirectory=previous.capabilityDirectory,directory=next.capabilityDirectory;
 return !priorDirectory||!directory||directory.observation>priorDirectory.observation||
  directory.observation===priorDirectory.observation&&JSON.stringify(priorDirectory)===JSON.stringify(directory);
}
/** Internal monotonic witness only, never rendered or supplied as authority.
 * An absent display retracts the visible values but cannot forget the last
 * reported runtime revision within the same action observation. */
export function nativeTaskSnapshotWitness(previous:NativeTaskSnapshot|undefined,next:NativeTaskSnapshot):NativeTaskSnapshot {
 if(previous?.projection.revision!==next.projection.revision)return next;
 return {...next,...(!next.display&&previous.display?{display:previous.display}:{}),
  ...(!next.capabilityDirectory&&previous.capabilityDirectory?{capabilityDirectory:previous.capabilityDirectory}:{})};
}
export function decodeNativeTaskSnapshot(raw:unknown):NativeTaskSnapshot|undefined{
 if(!obj(raw)||!fields(raw,['version','type','selection','projection'],['display','capabilityDirectory','configuration'])||raw.version!==1||raw.type!=='nativeOwner.snapshot')return;
 const selection=decodeNativeTaskSelection(raw.selection),p=raw.projection;
 if(!selection||!obj(p)||!keys(p,['revision','kind','canConnect','canSend','canStop','canClose','canReviewTask','canCancelTask'])||!revision(p.revision)||
  typeof p.canConnect!=='boolean'||p.canReviewTask!==false||p.canCancelTask!==false||typeof p.canSend!=='boolean'||typeof p.canStop!=='boolean'||typeof p.canClose!=='boolean'||p.canSend&&p.canStop)return;
 const kind=p.kind;
 if(selection.kind==='coordinator'&&kind!=='coordinator'||selection.kind==='independent'&&kind!=='independent'||
  selection.kind==='task'&&kind!=='manual'&&kind!=='pending_task'&&kind!=='running_task'||
  (kind==='pending_task'||kind==='running_task')&&(p.canConnect||p.canSend||p.canStop||p.canClose)||
  p.canConnect&&(kind!=='coordinator'&&kind!=='manual'&&kind!=='independent'||p.canSend||p.canStop||p.canClose))return;
 if(kind!=='coordinator'&&kind!=='independent'&&kind!=='manual'&&kind!=='pending_task'&&kind!=='running_task')return;
 const display=Object.hasOwn(raw,'display')?decodeNativeTaskDisplay(raw.display,p.revision):undefined;
 if(Object.hasOwn(raw,'display')&&(!display||p.canConnect||kind==='pending_task'||kind==='running_task'))return;
 const capabilityDirectory=Object.hasOwn(raw,'capabilityDirectory')?decodeNativeTaskCapabilityDirectory(raw.capabilityDirectory,p.revision):undefined;
 if(Object.hasOwn(raw,'capabilityDirectory')&&(!capabilityDirectory||p.canConnect||kind==='pending_task'))return;
 const configuration=Object.hasOwn(raw,'configuration')?decodeNativeTaskConfiguration(raw.configuration,p.revision):undefined;
 if(Object.hasOwn(raw,'configuration')&&(!configuration||kind!=='independent'||p.canConnect||p.canStop||!p.canClose))return;
 return {version:1,type:'nativeOwner.snapshot',selection,projection:{revision:p.revision,kind,canConnect:p.canConnect,canSend:p.canSend,canStop:p.canStop,canClose:p.canClose,canReviewTask:false,canCancelTask:false},...(display?{display}:{}),...(capabilityDirectory?{capabilityDirectory}:{}),...(configuration?{configuration}:{})};
}
export function decodeNativeTaskReceipt(raw:unknown):NativeTaskReceipt|undefined{
 if(!obj(raw)||!keys(raw,['revision','outcome'])||!revision(raw.revision)||raw.outcome!=='prompt_admitted'&&raw.outcome!=='requested'&&raw.outcome!=='review_opened'&&raw.outcome!=='unknown')return;
 return {revision:raw.revision,outcome:raw.outcome};
}
export function validNativeTaskInput(value:unknown,kind:NativeTaskSelection['kind']):value is string{
 if(typeof value!=='string'||!value.trim()||/[\u0000-\u0008\u000b\u000c\u000e-\u001f\u007f-\u009f]|[\uD800-\uDFFF]/u.test(value)||isReservedNewTaskCommand(value))return false;
 const bytes=new TextEncoder().encode(value).length;
 return bytes<=128*1024&&(kind!=='independent'||new TextEncoder().encode(value.trim()).length<=32*1024);
}
export interface NativeTaskUiState{
 identity:object;draft:string;busy:boolean;readOnly:boolean;
 canConnect:boolean;canSend:boolean;canStop:boolean;canClose:boolean;
 statusHint:string;isCurrent:()=>boolean;
 onDraft:(value:string)=>void;
 onIntent:(operation:NativeTaskOperation,text?:string)=>void;
 operation:(value:string)=>'send'|undefined;
}
/** The controller never sends on bind, snapshot, render, retry or refresh.
 * Only explicit native select and owner input/stop/close gestures call port.
 * Every action revision is consumed before entering the asynchronous port;
 * missing/uncertain receipt preserves draft and cannot replay that revision.
 */
export class NativeTaskController{
 private selection?:NativeTaskSelection;
 private snapshot?:NativeTaskSnapshot;
 private observed?:NativeTaskSnapshot;
 private binding:object={};
 private highest=0;
 private consumed=0;
 private pending?:{selection:NativeTaskSelection;revision:number};
 private selecting=false;
 private drafts=new Map<string,string>();
 private uncertain=new Set<string>();
 private dead=false;
 constructor(private readonly port:NativeTaskPort,private readonly changed:()=>void){}
 bind(raw:NativeTaskSelection|undefined){
  const selection=decodeNativeTaskSelection(raw);if(this.dead||same(selection,this.selection))return;
  this.binding={};this.selection=selection;this.snapshot=undefined;this.selecting=false;
 }
 /** Physical host withdraws the exact offered view (conceal/route/read
  * invalidation). Retain drafts and consumed high water, not stale rights. */
 invalidate(){if(this.dead)return;this.binding={};this.snapshot=undefined;this.selecting=false;this.changed();}
 dispose(){this.dead=true;this.binding={};this.selection=undefined;this.snapshot=undefined;this.observed=undefined;this.drafts.clear();this.uncertain.clear();}
 apply(raw:unknown):boolean{
  const next=decodeNativeTaskSnapshot(raw);
  if(this.dead||!next||!same(next.selection,this.selection)||next.projection.revision<this.highest)return false;
  if(next.projection.revision===this.highest){
   if(!this.snapshot)return false;
   if(JSON.stringify(this.snapshot)===JSON.stringify(next))return true;
   if(next.projection.revision<=this.consumed)return false;
  }
  if(!nativeTaskSnapshotAdvances(this.observed,next))return false;
  this.highest=next.projection.revision;this.snapshot=next;this.observed=nativeTaskSnapshotWitness(this.observed,next);this.changed();return true;
 }
 /** Explicit user-selected retained row only. Never call from polling/render.
  * Host must validate against its own actual read receipt and native owner. */
 async select():Promise<boolean>{
  const selection=this.selection,marker=this.binding;
  if(this.dead||!selection||this.selecting||this.pending)return false;
  this.selecting=true;this.snapshot=undefined;this.changed();
  let raw:unknown;
  try{raw=await this.port.select({version:1,type:'nativeOwner.select',selection})}catch{/* no guessed native state */}
  if(this.dead||this.binding!==marker)return false;
  this.selecting=false;const accepted=this.apply(raw);this.changed();return accepted;
 }
 ui(locale:'zh-CN'|'en-US'='zh-CN'):NativeTaskUiState|undefined{
  const selection=this.selection;if(this.dead||!selection)return;
  const binding=this.binding,snapshot=this.snapshot,key=actorKey(selection),p=snapshot?.projection;
  const current=()=>!this.dead&&this.binding===binding&&this.snapshot===snapshot;
  const busy=!!this.pending||this.selecting||!!p&&p.revision<=this.consumed;
  const enabled=!!p&&!busy;
  const label=(zh:string,en:string)=>locale==='en-US'?en:zh;
  const hint=this.uncertain.has(key)?label('操作结果未确认，请核对记录','Outcome unconfirmed; check history'):busy?label('等待状态更新','Waiting for status'):!p?label('当前未连接','Not connected'):p.canSend?label('Ctrl+Enter 发送','Ctrl+Enter Send'):'';
  return {identity:snapshot??binding,draft:this.drafts.get(key)??'',busy,readOnly:!p,canConnect:enabled&&p.canConnect,canSend:enabled&&p.canSend,canStop:enabled&&p.canStop,canClose:enabled&&p.canClose,statusHint:hint,
   isCurrent:current,onDraft:value=>{if(current()&&p)this.drafts.set(key,value)},operation:value=>current()&&enabled&&p.canSend&&validNativeTaskInput(value,selection.kind)?'send':undefined,
   onIntent:(operation,text)=>{if(current())void this.action(operation,text)}};
 }
 private async action(operation:NativeTaskOperation,text?:string){
  const selection=this.selection,snapshot=this.snapshot,p=snapshot?.projection;
  if(this.dead||!selection||!p||this.pending||this.selecting||p.revision<=this.consumed)return;
  let intent:NativeTaskActionIntent;
  if(operation==='send'&&p.canSend&&validNativeTaskInput(text,selection.kind)){intent={version:1,type:'nativeOwner.intent',revision:p.revision,operation,text}}
  else if((operation==='connect'&&p.canConnect||operation==='stop'&&p.canStop||operation==='close'&&p.canClose)&&text===undefined)intent={version:1,type:'nativeOwner.intent',revision:p.revision,operation};
  else return;
  const key=actorKey(selection),ticket={selection,revision:p.revision};
  this.consumed=p.revision;this.pending=ticket;
  if(intent.operation==='send')this.drafts.set(key,intent.text);
  this.changed();
  let receipt:NativeTaskReceipt|undefined;
  try{receipt=decodeNativeTaskReceipt(await this.port.action(intent))}catch{/* effect may already have crossed the writer */}
  if(this.dead||this.pending!==ticket)return;
  this.pending=undefined;
  const admitted=receipt?.revision===ticket.revision&&intent.operation==='send'&&receipt.outcome==='prompt_admitted';
  const requested=receipt?.revision===ticket.revision&&(intent.operation==='stop'||intent.operation==='close')&&receipt.outcome==='requested';
  const reviewed=receipt?.revision===ticket.revision&&intent.operation==='connect'&&receipt.outcome==='review_opened';
  if(admitted&&intent.operation==='send'&&this.drafts.get(key)===intent.text)this.drafts.delete(key);
  if(admitted||requested||reviewed)this.uncertain.delete(key);else this.uncertain.add(key);
  this.changed();
 }
}
