import {computed,Injectable,signal} from '@angular/core';
import type {BoardGraphProjection,BoardNodeInput} from '../../../../../src/board-projection.js';
import type {Role,TaskState} from '../../../../../src/contracts.js';
import type {BoardLocale,BoardSelection} from '../research-graph-store.js';

type Status=TaskState|'reserved'|'active'|'closed';
const states:Record<Status,readonly[string,string]>={
 pending:['待执行','Pending'],claimed:['已领取','Claimed'],running:['运行中','Running'],
 completed:['完成','Completed'],failed:['失败','Failed'],cancelled:['取消','Cancelled'],
 interrupted:['中断','Interrupted'],invalidated:['失效','Invalidated'],
 reserved:['待连接','Reserved'],active:['运行中','Active'],closed:['已退出','Closed'],
};
const roles:ReadonlySet<Role>=new Set(['coordinator','executor','verifier','writer','reviewer','researcher']);
function time(value:number|undefined):number|undefined{
 return typeof value==='number'&&Number.isSafeInteger(value)&&value>0&&value<=8_640_000_000_000_000?value:undefined;
}
interface Chronology{
 key:string;title:string;target:BoardSelection;status:Status;role?:Role;
 createdMs?:number;endedMs?:number;invalidatedMs?:number;ordinal:number;
}
function chronology(node:BoardNodeInput,ordinal:number):Chronology{
 const task=node.task;
 if(task){
  const role=task.actualAgent?.role??task.assignedRole?.role;
  return {key:'task:'+task.id,title:node.title,target:{kind:'task',id:task.id},status:task.status,role:role&&roles.has(role)?role:undefined,
   createdMs:time(task.times?.createdMs),endedMs:time(task.times?.endedMs),invalidatedMs:time(task.times?.invalidatedMs),ordinal};
 }
 // The current exact coordinator projection contains no creation/end timestamp.
 // Do not infer it from delegated children, current update or wall time.
 const main=node.coordinator!;
 return {key:'coordinator:'+main.conversationId,title:node.title,target:{kind:'coordinator',id:main.conversationId},status:main.phase,role:'coordinator',ordinal};
}
export interface BoardHistoryRow{
 key:string;title:string;target:BoardSelection;disabled:boolean;icon?:string;
 status:Status;statusLabel:string;createdLabel:string;createdIso?:string;
 tooltip:string;
}
export function projectBoardHistory(view:BoardGraphProjection,locale:BoardLocale):readonly BoardHistoryRow[]{
 const en=locale==='en-US';
 const rows=view.nodes.map(chronology);
 if(new Set(rows.map(row=>row.key)).size!==rows.length)return [];
 // No invented sort times, and no exclusion of terminal records. Preserve
 // authoritative order among equal or unknown creation timestamps.
 rows.sort((a,b)=>(b.createdMs??-1)-(a.createdMs??-1)||a.ordinal-b.ordinal);
 const short=new Intl.DateTimeFormat(locale,{month:'2-digit',day:'2-digit',hour:'2-digit',minute:'2-digit',hourCycle:'h23'});
 const exact=new Intl.DateTimeFormat(locale,{year:'numeric',month:'2-digit',day:'2-digit',hour:'2-digit',minute:'2-digit',second:'2-digit',hourCycle:'h23'});
 return rows.map(row=>{
  const statusLabel=states[row.status][en?1:0],
   createdLabel=row.createdMs===undefined?'—':short.format(row.createdMs);
  const tooltip=[row.title+' · '+statusLabel,(en?'Created: ':'创建：')+(row.createdMs===undefined?'—':exact.format(row.createdMs))];
  if(row.endedMs!==undefined)tooltip.push((en?'Ended: ':'结束：')+exact.format(row.endedMs));
  if(row.invalidatedMs!==undefined)tooltip.push((en?'Invalidated: ':'失效：')+exact.format(row.invalidatedMs));
  return {key:row.key,title:row.title,target:row.target,status:row.status,statusLabel,createdLabel,
   createdIso:row.createdMs===undefined?undefined:new Date(row.createdMs).toISOString(),
   icon:row.role?'icons/agent-'+row.role+'.svg':undefined,
   disabled:row.target.kind==='task'&&!view.canSelectTask,
   tooltip:tooltip.join('\n')};
 });
}
@Injectable()
export class BoardTaskHistoryStore{
 private readonly current=signal<BoardGraphProjection|null>(null);
 private readonly locale=signal<BoardLocale>('zh-CN');
 private retired=false;
 readonly rows=computed(()=>{const v=this.current();return v?projectBoardHistory(v,this.locale()):[];});
 readonly aria=computed(()=>this.locale()==='en-US'?'Task history':'任务历史');
 readonly heading=computed(()=>(this.locale()==='en-US'?'Tasks ':'任务 ')+this.rows().length);
 readonly coverage=computed(()=>this.current()?.partial?(this.locale()==='en-US'?'The board projection may be incomplete.':'看板信息可能不完整。'):undefined);
 readonly visible=computed(()=>this.current()!==null);
 /** Return true only for an accepted update in the same mounted scope. */
 update(view:BoardGraphProjection,locale:BoardLocale):boolean{
  if(this.retired)return false;
  const old=this.current();
  if(old&&(old.projectId!==view.projectId||old.generation!==view.generation)){
   // This component instance follows the owner's scope lifetime. A new scope
   // requires a remount, never a replay of an old component or focused row.
   this.retired=true;this.current.set(null);return false;
  }
  if(old&&view.revision<old.revision)return false;
  this.locale.set(locale);this.current.set(view);
  return old!==null;
 }
 /** Only select current persisted records via the already existing board
  * owner routes. Never issue a start/send/resume/reclaim or permission grant. */
 select(row:BoardHistoryRow,view:BoardGraphProjection):BoardSelection|undefined{
  if(this.retired||this.current()!==view||row.disabled||!this.rows().includes(row))return undefined;
  if(row.target.kind==='task'&&(!view.canSelectTask||!view.nodes.some(node=>node.task?.id===row.target.id)))return undefined;
  if(row.target.kind==='coordinator'&&(view.coordinatorId!=='coordinator:'+row.target.id||!view.nodes.some(node=>node.coordinator?.conversationId===row.target.id)))return undefined;
  return row.target;
 }
}
