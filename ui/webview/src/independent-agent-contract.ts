// Narrow browser projection for a fixed, private, compiled-in ACP peer.
// No model, provider, profile, path, project, arbitrary tool or execution fields.
import {decodeIndependentHistory,type IndependentChatHistory,type IndependentChatCursor} from './browser-host.js';
export type IndependentFixtureControl={viewId:string;operation:'start'|'send'|'stop'|'close';text?:string};
export interface IndependentFixtureView{
 viewId:string;phase:'disconnected'|'opening'|'ready'|'running'|'closing'|'closed'|'failed';
 outcome:'unspecified'|'completed'|'cancelled'|'interrupted'|'failed'|'cancelled_before_dispatch';
 canStart:boolean;canSend:boolean;canStop:boolean;canClose:boolean;archiveFailed:boolean;workerReaped:boolean;
 activeText?:string;epoch?:string;history:IndependentChatHistory[];
}
const uuid=(v:unknown):v is string=>typeof v==='string'&&/^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/.test(v);
const record=(v:unknown):v is Record<string,unknown>=>!!v&&typeof v==='object'&&!Array.isArray(v);
export const validFixtureInput=(v:unknown):v is string=>typeof v==='string'&&!!v.trim()&&new TextEncoder().encode(v).length<=4096&&!/[\u0000-\u0008\u000b\u000c\u000e-\u001f\u007f-\u009f]|[\uD800-\uDFFF]/u.test(v);
export function decodeIndependentFixtureControl(v:unknown):IndependentFixtureControl|undefined{
 if(!record(v)||!uuid(v.viewId)||!Object.keys(v).every(k=>['viewId','operation','text'].includes(k)))return;
 const operation=v.operation;
 if(operation==='send'&&validFixtureInput(v.text))return {viewId:v.viewId,operation,text:v.text};
 if((operation==='start'||operation==='stop'||operation==='close')&&!Object.hasOwn(v,'text'))return {viewId:v.viewId,operation};
}
export function decodeIndependentFixtureView(v:unknown):IndependentFixtureView|undefined{
 try{
 if(!record(v)||!uuid(v.viewId)||!Object.keys(v).every(k=>['viewId','phase','outcome','canStart','canSend','canStop','canClose','archiveFailed','workerReaped','activeText','epoch','history'].includes(k))||
 typeof v.phase!=='string'||!['disconnected','opening','ready','running','closing','closed','failed'].includes(v.phase)||
 typeof v.outcome!=='string'||!['unspecified','completed','cancelled','interrupted','failed','cancelled_before_dispatch'].includes(v.outcome)||
 !['canStart','canSend','canStop','canClose','archiveFailed','workerReaped'].every(k=>typeof v[k]==='boolean')||
 v.epoch!==undefined&&!uuid(v.epoch)||v.activeText!==undefined&&(typeof v.activeText!=='string'||new TextEncoder().encode(v.activeText).length>4352)||!Array.isArray(v.history)||!v.history.length||v.history.length>256)return;
 if(v.canStart&&(!v.workerReaped||v.archiveFailed)||v.canSend&&(v.phase!=='ready'||!v.epoch||v.workerReaped||v.archiveFailed)||
 v.canStop&&(v.phase!=='running'||!v.activeText||v.workerReaped)||v.canClose&&(!v.epoch||v.workerReaped)||v.workerReaped&&(v.canStop||v.canSend||v.canClose))return;
 const history:IndependentChatHistory[]=[];let cursor:IndependentChatCursor|undefined={messageIndex:0,byteOffset:0},total=0;
 for(const raw of v.history){
  if(!cursor||!record(raw)||!record(raw.summary))return;
  // First page's schema and exact summary/cursor come from the common
  // standalone history decoder; later pages cannot change the identity.
  const row=history[0]?.summary??raw.summary as unknown as IndependentChatHistory['summary'];
  const p=decodeIndependentHistory(raw,row,cursor);for(const c of p.chunks)total+=new TextEncoder().encode(c.text).length;
  if(total>2*1024*1024)return;history.push(p);cursor=p.next;
 }
 if(cursor)return;
 return {...v,history} as unknown as IndependentFixtureView;
 }catch{return undefined}
}
