/** Verified project-main projection. It is not a scheduler child task or an
 * active process assertion. Legacy projects can have no recorded main. */
import type {ProgressCounts,Role,TodoRow} from './contracts.js';
export interface CoordinatorMain {
  conversationId:string;revision:string;phase:'reserved'|'active'|'closed'|'interrupted';name:string;title?:string;summary?:string;
  todoCounts:ProgressCounts;todos:TodoRow[];delegations:{childTaskId:string;sourceConversationId:string;sequence:string;createdMs:number;targetRole:Exclude<Role,'coordinator'>}[];hasMoreDelegations:boolean;
}
export interface CoordinatorSnapshot {projectId:string;generation:string;viewRevision:number;main?:CoordinatorMain}
const rec=(x:unknown):x is Record<string,unknown>=>!!x&&typeof x==='object'&&!Array.isArray(x);
const only=(x:unknown,keys:string[]):x is Record<string,unknown>=>rec(x)&&Object.keys(x).every(k=>keys.includes(k));
const uuid=(x:unknown):x is string=>typeof x==='string'&&x!=='00000000-0000-0000-0000-000000000000'&&/^[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}$/.test(x);
const decimal=(x:unknown):x is string=>typeof x==='string'&&/^[1-9][0-9]{0,19}$/.test(x)&&BigInt(x)<=18446744073709551615n;
const num=(x:unknown):x is number=>typeof x==='number'&&Number.isSafeInteger(x)&&x>=0;
const text=(x:unknown,max:number):x is string=>typeof x==='string'&&x.length>0&&Array.from(x).length<=max&&!/[\u0000-\u001f\u007f-\u009f]/u.test(x);
const opt=(x:unknown,f:(v:unknown)=>boolean)=>x===undefined||f(x);
export function decodeCoordinatorSnapshot(v:unknown):CoordinatorSnapshot|undefined{
 if(!only(v,['projectId','generation','viewRevision','main'])||!uuid(v.projectId)||!decimal(v.generation)||!num(v.viewRevision)||v.viewRevision<1)return;
 if(v.main===undefined)return {projectId:v.projectId,generation:v.generation,viewRevision:v.viewRevision};
 const m=v.main;if(!only(m,['conversationId','revision','phase','name','title','summary','todoCounts','todos','delegations','hasMoreDelegations'])||!uuid(m.conversationId)||m.conversationId===v.projectId||!decimal(m.revision)||BigInt(m.revision)>BigInt(v.viewRevision)||typeof m.phase!=='string'||!['reserved','active','closed','interrupted'].includes(m.phase)||!text(m.name,128)||!opt(m.title,x=>text(x,16))||!opt(m.summary,x=>text(x,128))||!only(m.todoCounts,['done','total'])||!num(m.todoCounts.done)||!num(m.todoCounts.total)||m.todoCounts.done>m.todoCounts.total||m.todoCounts.total>256||!Array.isArray(m.todos)||m.todos.length>256||!Array.isArray(m.delegations)||m.delegations.length>256||typeof m.hasMoreDelegations!=='boolean')return;
 const todos:TodoRow[]=[];const ids=new Set<string>();
 for(const t of m.todos){if(!only(t,['id','title','status','startMs','endMs','invalidatedMs'])||!uuid(t.id)||ids.has(t.id)||!text(t.title,128)||(typeof t.status!=='string'||!['pending','running','done','invalidated'].includes(t.status))||!opt(t.startMs,num)||!opt(t.endMs,num)||!opt(t.invalidatedMs,num))return;ids.add(t.id);todos.push(t as unknown as TodoRow)}
 if(todos.filter(t=>t.status!=='invalidated').length!==m.todoCounts.total||todos.filter(t=>t.status==='done').length!==m.todoCounts.done)return;
 let last=0n;const children=new Set<string>();for(const d of m.delegations){if(!only(d,['childTaskId','sourceConversationId','sequence','createdMs','targetRole'])||!uuid(d.childTaskId)||d.childTaskId===m.conversationId||d.childTaskId===v.projectId||children.has(d.childTaskId)||d.sourceConversationId!==m.conversationId||!decimal(d.sequence)||BigInt(d.sequence)<=last||BigInt(d.sequence)>BigInt(m.revision)||!num(d.createdMs)||(typeof d.targetRole!=='string'||!['executor','verifier','reviewer','writer','researcher'].includes(d.targetRole)))return;last=BigInt(d.sequence);children.add(d.childTaskId)}
 return {projectId:v.projectId,generation:v.generation,viewRevision:v.viewRevision,main:{conversationId:m.conversationId,revision:m.revision,phase:m.phase as CoordinatorMain['phase'],name:m.name,title:m.title as string|undefined,summary:m.summary as string|undefined,todoCounts:{done:m.todoCounts.done,total:m.todoCounts.total},todos,delegations:m.delegations as CoordinatorMain['delegations'],hasMoreDelegations:m.hasMoreDelegations}};
}
