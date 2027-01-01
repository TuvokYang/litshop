/** Native research-owner presentation only. No owner token, profile alias,
 * project path, raw review or epoch goes into the packaged WebView. A local
 * revision only fences a rendered click; the extension and daemon hold the
 * authoritative one-use actor view. Plain browser never mounts this lane. */
import {type NativePhase} from './native-independent-contract.js';
import type {Role} from './contracts.js';
export type NativeResearchOperation='start'|'send'|'stop'|'close'|'reclaim'|'refresh'|'more'|'graph'|'resident'|'newtask';
export type NativeResearchActorKind='coordinator'|'manual';
export type NativeResearchConnectionFailure='launch'|'handshake'|'native_tools_unavailable'|'authentication_required'|'authentication_unavailable'|'authentication_declined'|'authentication_failed'|'load_unsupported'|'resume_unsupported'|'config_rejected'|'attach';
export type NativeResearchReclaim='requested'|'approved'|'rejected'|'consumed';
export interface NativeResearchState{
 phase:NativePhase;canStart:boolean;canSend:boolean;canStop:boolean;canClose:boolean;canReclaim:boolean;
 workerReaped:boolean;archiveFailed:boolean;activeText?:string;previewTruncated?:boolean;
 reclaim?:NativeResearchReclaim;connectionFailure?:NativeResearchConnectionFailure;
}
export interface NativeResearchMessage{human:boolean;text:string;complete:boolean}
export interface NativeResearchTodo{title:string;status:'pending'|'running'|'done'|'invalidated';startMs?:number;endMs?:number;invalidatedMs?:number}
export interface NativeResearchStatus{
 kind:NativeResearchActorKind;title:string;role:Role;summary?:string;
 todos?:NativeResearchTodo[];canControlGraph?:boolean;canControlResident?:boolean;canReplaceTask?:boolean;replacementOutcome?:'applied'|'uncertain';state:NativeResearchState;messages:NativeResearchMessage[];hasMore:boolean;historyIssue?:'missing'|'unavailable'|'limited';
}
export interface NativeResearchView extends NativeResearchStatus{
 version:1;type:'nativeResearch.snapshot';revision:number;locale:'zh-CN'|'en-US';busy:boolean;clearDraft?:string;
}
export type NativeResearchIntent={version:1;type:'nativeResearch.ready'}|{version:1;type:'nativeResearch.intent';revision:number;operation:NativeResearchOperation;text?:string};
const obj=(v:unknown):v is Record<string,unknown>=>!!v&&typeof v==='object'&&!Array.isArray(v);
const keys=(v:Record<string,unknown>,required:string[],optional:string[]=[])=>required.every(k=>Object.hasOwn(v,k))&&Object.keys(v).every(k=>required.includes(k)||optional.includes(k));
const uint=(v:unknown):v is number=>typeof v==='number'&&Number.isSafeInteger(v)&&v>0;
const bytes=(v:string)=>new TextEncoder().encode(v).byteLength;
const text=(v:unknown,max:number,multi=false):v is string=>typeof v==='string'&&bytes(v)<=max&&!(multi?/[\u0000-\u0008\u000b\u000c\u000e-\u001f\u007f-\u009f]/u:/[\u0000-\u001f\u007f-\u009f]/u).test(v)&&!/[\uD800-\uDFFF]/u.test(v);
export const validNativeResearchInput=(v:unknown):v is string=>text(v,128*1024,true)&&!!v.trim();
// Match Rust split_whitespace/trim semantics. The exact first token is
// always reserved locally, even with invalid arguments or no owner capability.
export const isReservedNewTaskCommand=(v:unknown):boolean=>typeof v==='string'&&/^\p{White_Space}*\/newtask(?:\p{White_Space}|$)/u.test(v);
export const isNewTaskCommand=(v:unknown):boolean=>typeof v==='string'&&/^\p{White_Space}*\/newtask\p{White_Space}*$/u.test(v);
// A reserved slash command never falls through to an ACP model prompt.
export function nativeComposerOperation(value:string,view:Pick<NativeResearchView,'busy'|'kind'|'state'|'canReplaceTask'|'replacementOutcome'>):'newtask'|'send'|undefined{
 if(view.busy||view.replacementOutcome)return;
 if(isReservedNewTaskCommand(value))return isNewTaskCommand(value)&&view.kind==='manual'&&view.canReplaceTask&&view.state.workerReaped&&!view.state.archiveFailed?'newtask':undefined;
 return view.state.canSend&&validNativeResearchInput(value)?'send':undefined;
}
const incl=<T extends string>(v:unknown,values:readonly T[]):v is T=>typeof v==='string'&&(values as readonly string[]).includes(v);
const roles=['coordinator','executor','verifier','reviewer','researcher','writer'] as const;
const phases=['disconnected','opening','ready','running','closing','closed','failed'] as const;
const connectionFailures=['launch','handshake','native_tools_unavailable','authentication_required','authentication_unavailable','authentication_declined','authentication_failed','load_unsupported','resume_unsupported','config_rejected','attach'] as const;
export function nativeResearchFailureLabel(reason:NativeResearchConnectionFailure,locale:'zh-CN'|'en-US') {const labels:Record<NativeResearchConnectionFailure,readonly [string,string]>={launch:['Agent 启动失败','Agent launch failed'],handshake:['ACP 握手失败','ACP handshake failed'],native_tools_unavailable:['Agent 不支持所需原生工具','Required native tools unavailable'],authentication_required:['Agent 需要认证','Agent authentication required'],authentication_unavailable:['认证方式不可用','Authentication unavailable'],authentication_declined:['认证已取消','Authentication declined'],authentication_failed:['认证失败','Authentication failed'],load_unsupported:['Agent 不支持载入会话','Agent session load unsupported'],resume_unsupported:['Agent 不支持恢复会话','Agent session resume unsupported'],config_rejected:['Agent 拒绝配置','Agent configuration rejected'],attach:['Agent 会话连接失败','Agent session attach failed']};return labels[reason][locale==='en-US'?1:0]}
const reclaimStates=['requested','approved','rejected','consumed'] as const;
export function decodeNativeResearchIntent(raw:unknown):NativeResearchIntent|undefined{
 if(!obj(raw)||raw.version!==1)return;
 if(raw.type==='nativeResearch.ready'&&keys(raw,['version','type']))return {version:1,type:'nativeResearch.ready'};
 if(raw.type!=='nativeResearch.intent'||!keys(raw,['version','type','revision','operation'],['text'])||!uint(raw.revision))return;
 if(raw.operation==='send'&&validNativeResearchInput(raw.text)&&!isReservedNewTaskCommand(raw.text))return {version:1,type:'nativeResearch.intent',revision:raw.revision,operation:'send',text:raw.text};
 if(incl(raw.operation,['start','stop','close','reclaim','refresh','more','graph','resident','newtask'] as const)&&!Object.hasOwn(raw,'text'))return {version:1,type:'nativeResearch.intent',revision:raw.revision,operation:raw.operation};
}
export function decodeNativeResearchView(raw:unknown):NativeResearchView|undefined{
 if(!obj(raw)||!keys(raw,['version','type','revision','locale','kind','title','role','state','messages','hasMore','busy'],['summary','clearDraft','historyIssue','todos','canControlGraph','canControlResident','canReplaceTask','replacementOutcome'])||raw.version!==1||raw.type!=='nativeResearch.snapshot'||!uint(raw.revision)||!incl(raw.locale,['zh-CN','en-US'] as const)||!incl(raw.kind,['coordinator','manual'] as const)||!incl(raw.role,roles)||((raw.kind==='coordinator')!==(raw.role==='coordinator'))||!text(raw.title,512)||!raw.title.trim()||raw.summary!==undefined&&!text(raw.summary,1024,true)||raw.historyIssue!==undefined&&!incl(raw.historyIssue,['missing','unavailable','limited'] as const)||raw.canControlGraph!==undefined&&(typeof raw.canControlGraph!=='boolean'||raw.kind!=='coordinator')||raw.canControlResident!==undefined&&(typeof raw.canControlResident!=='boolean'||raw.kind!=='coordinator')||raw.canReplaceTask!==undefined&&(typeof raw.canReplaceTask!=='boolean'||raw.kind!=='manual')||raw.replacementOutcome!==undefined&&(!incl(raw.replacementOutcome,['applied','uncertain'] as const)||raw.kind!=='manual')||typeof raw.hasMore!=='boolean'||typeof raw.busy!=='boolean'||raw.clearDraft!==undefined&&!validNativeResearchInput(raw.clearDraft))return;
 let todos:NativeResearchTodo[]|undefined;
 if(raw.todos!==undefined){if(raw.kind!=='coordinator'||!Array.isArray(raw.todos)||raw.todos.length>256)return;todos=[];for(const row of raw.todos){if(!obj(row)||!keys(row,['title','status'],['startMs','endMs','invalidatedMs'])||!text(row.title,512)||!row.title.trim()||!incl(row.status,['pending','running','done','invalidated'] as const)||['startMs','endMs','invalidatedMs'].some(k=>row[k]!==undefined&&!uint(row[k])))return;todos.push({title:row.title,status:row.status,...(row.startMs!==undefined?{startMs:row.startMs as number}:{}),...(row.endMs!==undefined?{endMs:row.endMs as number}:{}),...(row.invalidatedMs!==undefined?{invalidatedMs:row.invalidatedMs as number}:{})})}}
 const s=raw.state;if(!obj(s)||!keys(s,['phase','canStart','canSend','canStop','canClose','canReclaim','archiveFailed','workerReaped'],['activeText','previewTruncated','reclaim','connectionFailure'])||!incl(s.phase,phases)||!['canStart','canSend','canStop','canClose','canReclaim','archiveFailed','workerReaped'].every(k=>typeof s[k]==='boolean')||s.activeText!==undefined&&!text(s.activeText,64*1024,true)||s.previewTruncated!==undefined&&typeof s.previewTruncated!=='boolean'||s.reclaim!==undefined&&!incl(s.reclaim,reclaimStates)||s.connectionFailure!==undefined&&(!incl(s.connectionFailure,connectionFailures)||s.phase!=='failed'))return;
 if(s.canStart&&(!s.workerReaped||s.archiveFailed)||s.canSend&&(s.phase!=='ready'||s.workerReaped||s.archiveFailed)||s.canStop&&(s.phase!=='running'||s.workerReaped)||s.canClose&&(s.workerReaped||!['opening','ready','running'].includes(s.phase))||s.canReclaim&&(raw.kind!=='manual'||s.archiveFailed)||(s.reclaim!==undefined&&raw.kind!=='manual')||s.workerReaped&&(s.canSend||s.canStop||s.canClose)||(s.previewTruncated||s.activeText!==undefined)&&s.phase!=='running')return;
 if(raw.canReplaceTask===true&&(!s.workerReaped||s.archiveFailed||s.canSend||s.canStop||s.canClose||raw.replacementOutcome!==undefined))return;
 if(raw.replacementOutcome!==undefined&&(raw.canReplaceTask===true||s.canStart||s.canSend||s.canStop||s.canClose||s.canReclaim||!s.workerReaped||raw.hasMore))return;
 if(!Array.isArray(raw.messages)||raw.messages.length>8192)return;let total=0;const messages:NativeResearchMessage[]=[];
 for(const [i,m] of raw.messages.entries()){
  if(!obj(m)||!keys(m,['human','text','complete'])||typeof m.human!=='boolean'||!text(m.text,2*1024*1024,true)||typeof m.complete!=='boolean'||!m.complete&&(i!==raw.messages.length-1||!raw.hasMore)||(total+=bytes(m.text))>2*1024*1024)return;
  messages.push({human:m.human,text:m.text,complete:m.complete});
 }
 return {version:1,type:'nativeResearch.snapshot',revision:raw.revision,locale:raw.locale,kind:raw.kind,title:raw.title,role:raw.role,...(raw.canControlResident===true?{canControlResident:true}:{}),...(raw.canControlGraph===true?{canControlGraph:true}:{}),...(raw.canReplaceTask===true?{canReplaceTask:true}:{}),...(raw.replacementOutcome!==undefined?{replacementOutcome:raw.replacementOutcome}:{}),state:s as unknown as NativeResearchState,messages,hasMore:raw.hasMore,busy:raw.busy,...(raw.summary!==undefined?{summary:raw.summary}:{}),...(raw.historyIssue!==undefined?{historyIssue:raw.historyIssue}:{}),...(todos!==undefined?{todos}:{}),...(raw.clearDraft!==undefined?{clearDraft:raw.clearDraft}:{})};
}
