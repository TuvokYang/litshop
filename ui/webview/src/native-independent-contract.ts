// Packaged native WebView presentation, not a browser RPC or a permission.
// Session/profile/review IDs and credentials never cross this UI boundary.
import {decodeIndependentHistory,type IndependentChatHistory,type IndependentChatCursor} from './browser-host.js';
export type NativePhase='disconnected'|'opening'|'ready'|'running'|'closing'|'closed'|'failed';
export type NativeOutcome='unspecified'|'completed'|'cancelled'|'interrupted'|'failed'|'cancelled_before_dispatch';
export interface NativeIndependentState{
 phase:NativePhase;outcome:NativeOutcome;canStart:boolean;canSend:boolean;canStop:boolean;canClose:boolean;
 archiveFailed:boolean;workerReaped:boolean;activeText?:string;previewTruncated?:boolean;
}
export interface NativeIndependentView{version:1;type:'nativeChat.snapshot';revision:number;locale:'zh-CN'|'en-US';state:NativeIndependentState;history:IndependentChatHistory[];busy:boolean;clearDraft?:string}
export type NativeIndependentIntent={version:1;type:'nativeChat.ready'}|{version:1;type:'nativeChat.intent';revision:number;operation:'start'|'send'|'stop'|'close'|'refresh'|'more';text?:string};
const record=(x:unknown):x is Record<string,unknown>=>!!x&&typeof x==='object'&&!Array.isArray(x);
const keys=(x:Record<string,unknown>,required:string[],optional:string[]=[])=>required.every(k=>Object.hasOwn(x,k))&&Object.keys(x).every(k=>required.includes(k)||optional.includes(k));
const rev=(v:unknown):v is number=>typeof v==='number'&&Number.isSafeInteger(v)&&v>0;
const bytes=(s:string)=>new TextEncoder().encode(s).byteLength;
const safe=(s:unknown,max:number):s is string=>typeof s==='string'&&bytes(s)<=max&&!/[\u0000-\u0008\u000b\u000c\u000e-\u001f\u007f-\u009f]|[\uD800-\uDFFF]/u.test(s);
export const validNativeInput=(x:unknown):x is string=>safe(x,448*1024)&&!!x.trim();
export function decodeNativeIndependentIntent(raw:unknown):NativeIndependentIntent|undefined{
 if(!record(raw)||raw.version!==1)return;
 if(raw.type==='nativeChat.ready'&&keys(raw,['version','type']))return {version:1,type:'nativeChat.ready'};
 if(raw.type!=='nativeChat.intent'||!keys(raw,['version','type','revision','operation'],['text'])||!rev(raw.revision))return;
 const op=raw.operation;
 if(op==='send'&&validNativeInput(raw.text))return {version:1,type:'nativeChat.intent',revision:raw.revision,operation:op,text:raw.text};
 if((op==='start'||op==='stop'||op==='close'||op==='refresh'||op==='more')&&!Object.hasOwn(raw,'text'))return {version:1,type:'nativeChat.intent',revision:raw.revision,operation:op};
}
export function decodeNativeIndependentView(raw:unknown):NativeIndependentView|undefined{
 try{
 if(!record(raw)||!keys(raw,['version','type','revision','locale','state','history','busy'],['clearDraft'])||raw.version!==1||raw.type!=='nativeChat.snapshot'||!rev(raw.revision)||!['zh-CN','en-US'].includes(String(raw.locale))||typeof raw.busy!=='boolean'||raw.clearDraft!==undefined&&!validNativeInput(raw.clearDraft))return;
 const s=raw.state;
 if(!record(s)||!keys(s,['phase','outcome','canStart','canSend','canStop','canClose','archiveFailed','workerReaped'],['activeText','previewTruncated'])||!['disconnected','opening','ready','running','closing','closed','failed'].includes(String(s.phase))||!['unspecified','completed','cancelled','interrupted','failed','cancelled_before_dispatch'].includes(String(s.outcome))||!['canStart','canSend','canStop','canClose','archiveFailed','workerReaped'].every(k=>typeof s[k]==='boolean')||s.activeText!==undefined&&!safe(s.activeText,64*1024)||s.previewTruncated!==undefined&&typeof s.previewTruncated!=='boolean')return;
 if(s.canStart&&(!s.workerReaped||s.archiveFailed)||s.canSend&&(s.phase!=='ready'||s.workerReaped||s.archiveFailed)||s.canStop&&(s.phase!=='running'||s.workerReaped)||s.canClose&&(s.workerReaped||['closing','closed','failed'].includes(String(s.phase)))||s.workerReaped&&(s.canSend||s.canStop||s.canClose))return;
 if(!Array.isArray(raw.history)||!raw.history.length||raw.history.length>256)return;
 let cursor:IndependentChatCursor|undefined={messageIndex:0,byteOffset:0},total=0;
 const history:IndependentChatHistory[]=[];
 for(const p of raw.history){
  if(!cursor||!record(p)||!record(p.summary))return;
  const decoded=decodeIndependentHistory(p,history[0]?.summary??p.summary as unknown as IndependentChatHistory['summary'],cursor);
  for(const c of decoded.chunks){if((total+=bytes(c.text))>2*1024*1024)return}
  history.push(decoded);cursor=decoded.next;
 }
 return {version:1,type:'nativeChat.snapshot',revision:raw.revision,locale:raw.locale as NativeIndependentView['locale'],state:s as unknown as NativeIndependentState,history,busy:raw.busy,...(raw.clearDraft!==undefined?{clearDraft:raw.clearDraft}:{})};
 }catch{return undefined}
}
