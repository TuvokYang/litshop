/** Shared board history uses the exact host-verified task projection only. */
import type {BoardGraphProjection,BoardNodeInput} from './research-board-shell.js';
import type {Role,TaskState} from './contracts.js';
export type HistoryRow={id:string;kind:'task'|'coordinator';title:string;role?:Role;status:TaskState| 'reserved'|'active'|'closed';createdMs?:number;endedMs?:number;ordinal:number};
const actualTime=(v:number|undefined)=>typeof v==='number'&&Number.isSafeInteger(v)&&v>0&&v<=8_640_000_000_000_000?v:undefined;
export function boardHistoryRows(nodes:readonly BoardNodeInput[]):HistoryRow[]{
 return nodes.map((n,ordinal):HistoryRow=>n.task?{id:n.task.id,kind:'task',title:n.title,role:n.task.actualAgent?.role??n.task.assignedRole?.role,status:n.task.status,createdMs:actualTime(n.task.times?.createdMs),endedMs:actualTime(n.task.times?.endedMs??n.task.times?.invalidatedMs),ordinal}:{id:n.coordinator.conversationId,kind:'coordinator',title:n.title,role:'coordinator',status:n.coordinator.phase,ordinal}).sort((a,b)=>(b.createdMs??-1)-(a.createdMs??-1)||a.ordinal-b.ordinal);
}
const stateNames={pending:['待执行','Pending'],claimed:['已领取','Claimed'],running:['运行中','Running'],completed:['完成','Completed'],failed:['失败','Failed'],cancelled:['取消','Cancelled'],interrupted:['中断','Interrupted'],invalidated:['失效','Invalidated'],reserved:['待连接','Reserved'],active:['运行中','Active'],closed:['已退出','Closed']} as const;
export class ResearchTaskHistory {
 readonly root:HTMLElement;private list:HTMLElement;private readonly label:HTMLElement;private readonly locale:()=>string;private entries=new Map<string,{item:HTMLButtonElement;signature:string}>();
 constructor(private readonly doc:Document,locale:()=>string,private readonly select:(id:string,kind:'task'|'coordinator')=>void){
  this.locale=locale;this.root=this.el('aside','research-board-history');const head=this.el('div','research-board-history-heading');this.label=this.el('span','');head.append(this.label);this.list=this.el('div','research-board-history-list');this.root.append(head,this.list);
 }
 private el<K extends keyof HTMLElementTagNameMap>(tag:K,cls:string,text?:string){const n=this.doc.createElement(tag);n.className=cls;if(text!==undefined)n.textContent=text;return n}
 update(view:BoardGraphProjection){
  const lang=this.locale()==='en-US'?'en-US':'zh-CN',en=lang==='en-US',rows=boardHistoryRows(view.nodes);
  this.label.textContent=(en?'Tasks':'任务')+' '+rows.length+(view.partial?'+':'');
  this.root.setAttribute('aria-label',en?'Task history':'任务历史');
  const scroll=this.list.scrollTop,focused=this.doc.activeElement;const children:HTMLButtonElement[]=[];const next=new Map<string,{item:HTMLButtonElement;signature:string}>();
  const format=(ms:number|undefined)=>ms===undefined?'—':new Intl.DateTimeFormat(lang,{month:'2-digit',day:'2-digit',hour:'2-digit',minute:'2-digit',hourCycle:'h23'}).format(ms);
  for(const row of rows){
   const key=row.kind+':'+row.id,disabled=row.kind==='task'&&!view.canSelectTask,signature=JSON.stringify([lang,row.title,row.role,row.status,row.createdMs,row.endedMs,disabled]);
   const old=this.entries.get(key);
   const item=old?.item??this.el('button','research-board-history-row');
   item.type='button';item.disabled=disabled;
   if(old?.signature===signature){next.set(key,old);children.push(item);continue;}
   const title=this.el('span','research-board-history-title');if(row.role){const icon=this.el('img','research-board-history-icon');icon.src=new URL('icons/agent-'+row.role+'.svg',import.meta.url).href;icon.alt='';icon.setAttribute('aria-hidden','true');title.append(icon)}title.append(this.el('span','research-board-history-name',row.title));
   const detail=this.el('span','research-board-history-meta');detail.append(this.el('time','',format(row.createdMs)),this.el('span','research-board-history-state '+row.status,stateNames[row.status][en?1:0]));
   item.title=row.title+' · '+stateNames[row.status][en?1:0]+'\n'+(en?'Created: ':'创建：')+format(row.createdMs)+(row.endedMs!==undefined?'\n'+(en?'Ended: ':'结束：')+format(row.endedMs):'');
   item.onclick=()=>{if(!item.disabled&&this.entries.get(key)?.item===item)this.select(row.id,row.kind)};item.replaceChildren(title,detail);next.set(key,{item,signature});children.push(item);
  }
  // Polling must not replace an existing clickable row under the pointer or
  // discard keyboard focus. Update only changed contents and move only when
  // the actual creation-time ordering changes.
  for(const [key,old] of this.entries)if(!next.has(key))old.item.remove();
  for(let i=0;i<children.length;i++){const item=children[i]!,at=this.list.children.item(i);if(at!==item)this.list.insertBefore(item,at)}
  this.entries=next;
  if(focused&&this.doc.activeElement!==focused){const retained=children.find(item=>item===focused&&!item.disabled);retained?.focus({preventScroll:true})}
  this.list.scrollTop=scroll;
 }
}
