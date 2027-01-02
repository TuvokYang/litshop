// Exact private wire schema from the canonical native-host branch (f5a9f6d6).
// Reconcile this source with the original shared module on the normal host branch merge.
// Private, host-injected native task control. Ordinary browser/VS Code
// read adapters never construct this port. Selection values are the existing
// PUBLIC retained-read identifiers, not native root/path/session authority.
// The actual STA host must independently bind the same physical read receipt.
import {isReservedNewTaskCommand} from '../../../../../src/native-research-contract.js';

export type NativeTaskSelection=
 | {kind:'task';projectId:string;generation:string;viewRevision:number;taskId:string;taskRevision:string}
 | {kind:'coordinator';projectId:string;generation:string;viewRevision:number;conversationId:string;mainRevision:string}
 | {kind:'independent';chatId:string;catalogRevision:string};
export type NativeTaskOperation='connect'|'send'|'stop'|'close';
export type NativeTaskActionIntent={version:1;type:'nativeOwner.intent';revision:number;operation:'send';text:string}|{version:1;type:'nativeOwner.intent';revision:number;operation:'connect'|'stop'|'close'};
export interface NativeTaskSelectIntent {version:1;type:'nativeOwner.select';selection:NativeTaskSelection}
export type NativeTaskKind='coordinator'|'manual'|'pending_task'|'running_task'|'independent';
export interface NativeTaskProjection{
 revision:number;kind:NativeTaskKind;
 canConnect:boolean;canSend:boolean;canStop:boolean;canClose:boolean;canReviewTask:false;canCancelTask:false;
}
export interface NativeTaskSnapshot{version:1;type:'nativeOwner.snapshot';selection:NativeTaskSelection;projection:NativeTaskProjection}
export interface NativeTaskReceipt{revision:number;outcome:'prompt_admitted'|'requested'|'review_opened'|'unknown'}
/** No transport implementation/default fetch/global message listener here.
 * Only a real physical owner can inject this specific closed port. */
export interface NativeTaskPort {
 select(intent:NativeTaskSelectIntent):Promise<unknown>;
 action(intent:NativeTaskActionIntent):Promise<unknown>;
}
const obj=(x:unknown):x is Record<string,unknown>=>!!x&&typeof x==='object'&&!Array.isArray(x);
const keys=(x:Record<string,unknown>,required:readonly string[])=>required.every(k=>Object.hasOwn(x,k))&&Object.keys(x).length===required.length;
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
export function decodeNativeTaskSnapshot(raw:unknown):NativeTaskSnapshot|undefined{
 if(!obj(raw)||!keys(raw,['version','type','selection','projection'])||raw.version!==1||raw.type!=='nativeOwner.snapshot')return;
 const selection=decodeNativeTaskSelection(raw.selection),p=raw.projection;
 if(!selection||!obj(p)||!keys(p,['revision','kind','canConnect','canSend','canStop','canClose','canReviewTask','canCancelTask'])||!revision(p.revision)||
  typeof p.canConnect!=='boolean'||p.canReviewTask!==false||p.canCancelTask!==false||typeof p.canSend!=='boolean'||typeof p.canStop!=='boolean'||typeof p.canClose!=='boolean'||p.canSend&&p.canStop)return;
 const kind=p.kind;
 if(selection.kind==='coordinator'&&kind!=='coordinator'||selection.kind==='independent'&&kind!=='independent'||
  selection.kind==='task'&&kind!=='manual'&&kind!=='pending_task'&&kind!=='running_task'||
  (kind==='pending_task'||kind==='running_task')&&(p.canConnect||p.canSend||p.canStop||p.canClose)||
  p.canConnect&&(kind!=='coordinator'&&kind!=='manual'&&kind!=='independent'||p.canSend||p.canStop||p.canClose))return;
 if(kind!=='coordinator'&&kind!=='independent'&&kind!=='manual'&&kind!=='pending_task'&&kind!=='running_task')return;
 return {version:1,type:'nativeOwner.snapshot',selection,projection:{revision:p.revision,kind,canConnect:p.canConnect,canSend:p.canSend,canStop:p.canStop,canClose:p.canClose,canReviewTask:false,canCancelTask:false}};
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
