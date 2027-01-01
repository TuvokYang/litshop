// Private presentation contract for a separately reviewed Quick Assistant owner.
// This is not a public RPC, launch grant, transcript storage, or workspace API.
export type QuickAssistantOperation='send'|'stop'|'new'|'reference'|'attach';
export type QuickAssistantPhase='unavailable'|'opening'|'ready'|'running'|'closing'|'failed';
export interface QuickAssistantSnapshot {
 version:1; type:'quickAssistant.snapshot';
 /** Fresh opaque presentation binding, issued by the actual window owner. */
 binding:string; revision:number; thread:string;
 phase:QuickAssistantPhase;
 canSend:boolean; canStop:boolean; canNew:boolean; canReference:boolean; canAttach:boolean;
 /** Guarded visible suffix, never tool arguments, system prompts or receipts. */
 messages:{role:'user'|'assistant';text:string}[];
 activeText?:string;
 /** Only actual reported token usage; absent if unknown. */
 context?:{used:number;size:number};
 selection?:{references:number;attachments:number};
 /** Admission/drop acknowledgement, not model completion or persistence. */
 ack?:{request:number;accepted:boolean};
}
export type QuickAssistantIntent={
 version:1; type:'quickAssistant.intent'; binding:string;revision:number;thread:string;request:number;
}&({operation:'send';text:string}|{operation:Exclude<QuickAssistantOperation,'send'>});
export interface QuickAssistantHost {
 /** Already owned/reviewed window. No renderer-owned provider, RPC discovery or workspace. */
 readonly binding:string;
 dispatch(intent:QuickAssistantIntent):void;
}
const record=(x:unknown):x is Record<string,unknown>=>!!x&&typeof x==='object'&&!Array.isArray(x);
const keys=(x:Record<string,unknown>,required:string[],optional:string[]=[])=>required.every(k=>Object.hasOwn(x,k))&&Object.keys(x).every(k=>required.includes(k)||optional.includes(k));
const positive=(x:unknown):x is number=>typeof x==='number'&&Number.isSafeInteger(x)&&x>0;
const natural=(x:unknown):x is number=>typeof x==='number'&&Number.isSafeInteger(x)&&x>=0;
const bytes=(s:string)=>new TextEncoder().encode(s).byteLength;
const safeText=(x:unknown,max:number):x is string=>typeof x==='string'&&bytes(x)<=max&&!/[\u0000-\u0008\u000b\u000c\u000e-\u001f\u007f-\u009f]|[\uD800-\uDFFF]/u.test(x);
export const quickAssistantToken=(x:unknown):x is string=>typeof x==='string'&&/^[a-zA-Z0-9_-]{16,96}$/.test(x);
export const validQuickAssistantInput=(x:unknown):x is string=>safeText(x,64*1024)&&!!x.trim();
export function decodeQuickAssistantIntent(raw:unknown):QuickAssistantIntent|undefined{
 if(!record(raw)||!keys(raw,['version','type','binding','revision','thread','request','operation'],['text'])||
 raw.version!==1||raw.type!=='quickAssistant.intent'||!quickAssistantToken(raw.binding)||!quickAssistantToken(raw.thread)||!positive(raw.revision)||!positive(raw.request))return;
 const common={version:1 as const,type:'quickAssistant.intent' as const,binding:raw.binding,revision:raw.revision,thread:raw.thread,request:raw.request};
 const operation=raw.operation;
 if(operation==='send'&&validQuickAssistantInput(raw.text))return {...common,operation,text:raw.text};
 if((operation==='stop'||operation==='new'||operation==='reference'||operation==='attach')&&!Object.hasOwn(raw,'text'))return {...common,operation};
}
export function decodeQuickAssistantSnapshot(raw:unknown):QuickAssistantSnapshot|undefined{
 try{
 if(!record(raw)||!keys(raw,['version','type','binding','revision','thread','phase','canSend','canStop','canNew','canReference','canAttach','messages'],['activeText','context','selection','ack'])||
 raw.version!==1||raw.type!=='quickAssistant.snapshot'||!quickAssistantToken(raw.binding)||!quickAssistantToken(raw.thread)||!positive(raw.revision)||
 (raw.phase!=='unavailable'&&raw.phase!=='opening'&&raw.phase!=='ready'&&raw.phase!=='running'&&raw.phase!=='closing'&&raw.phase!=='failed')||
 typeof raw.canSend!=='boolean'||typeof raw.canStop!=='boolean'||typeof raw.canNew!=='boolean'||typeof raw.canReference!=='boolean'||typeof raw.canAttach!=='boolean')return;
 // No inferred controls from a phase label, and no overlapping sends/stops.
 if((raw.canSend||raw.canReference||raw.canAttach)&&raw.phase!=='ready'||raw.canStop&&raw.phase!=='running'||
 raw.canNew&&raw.phase!=='ready'&&raw.phase!=='failed'||raw.activeText!==undefined&&(raw.phase!=='running'||!safeText(raw.activeText,64*1024)))return;
 if(!Array.isArray(raw.messages)||raw.messages.length>128)return;
 let total=0;
 const messages:QuickAssistantSnapshot['messages']=[];
 for(const m of raw.messages){
  if(!record(m)||!keys(m,['role','text'])||(m.role!=='user'&&m.role!=='assistant')||!safeText(m.text,64*1024)||(total+=bytes(m.text))>512*1024)return;
  messages.push({role:m.role,text:m.text});
 }
 const context=raw.context;
 if(context!==undefined&&(!record(context)||!keys(context,['used','size'])||!natural(context.used)||!positive(context.size)))return;
 const selection=raw.selection;
 if(selection!==undefined&&(!record(selection)||!keys(selection,['references','attachments'])||!natural(selection.references)||!natural(selection.attachments)||selection.references>128||selection.attachments>128))return;
 const ack=raw.ack;
 if(ack!==undefined&&(!record(ack)||!keys(ack,['request','accepted'])||!positive(ack.request)||typeof ack.accepted!=='boolean'))return;
 return {version:1,type:'quickAssistant.snapshot',binding:raw.binding,revision:raw.revision,thread:raw.thread,phase:raw.phase,canSend:raw.canSend,canStop:raw.canStop,canNew:raw.canNew,canReference:raw.canReference,canAttach:raw.canAttach,messages,
  ...(raw.activeText!==undefined?{activeText:raw.activeText as string}:{}),
  ...(context!==undefined?{context:{used:context.used as number,size:context.size as number}}:{}),
  ...(selection!==undefined?{selection:{references:selection.references as number,attachments:selection.attachments as number}}:{}),
  ...(ack!==undefined?{ack:{request:ack.request as number,accepted:ack.accepted as boolean}}:{})};
 }catch{return undefined;}
}
