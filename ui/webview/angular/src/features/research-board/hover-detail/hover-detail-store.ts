import {DestroyRef,inject,Injectable,signal} from '@angular/core';
import type {BoardGraphProjection,BoardNodeInput} from '../../../../../src/board-projection.js';
import {boardCardPresentation,boardCoordinatorPresentation} from '../../../../../src/board-card-presentation.js';
import {decodeCoordinatorSnapshot} from '../../../../../src/coordinator-presentation.js';
import {decodeTaskCardDetail,decodeTaskCardDetailQuery,type TaskCardDetail} from '../../../../../src/task-card-details.js';
import type {TaskCardDetailLoader} from '../../../../../src/task-card-details.js';
import {taskDisplayTitle,type TodoRow} from '../../../../../src/contracts.js';

type Locale='zh-CN'|'en-US';
export interface BoardHoverContext {projection:BoardGraphProjection;locale:Locale;loadDetails?:TaskCardDetailLoader}
export interface HoverTodo {id:string;title:string;status:TodoRow['status'];label:string;times:readonly string[];reason?:string}
export interface HoverMetric {label:string;value:string;basis:string}
export interface HoverView {nodeId:string;title:string;originalTitle?:string;status:string;agent?:string;summary?:string;count:string;metrics:readonly HoverMetric[];times:readonly string[];todos:readonly HoverTodo[];partial?:string;unavailable?:string}
type Active={nodeId:string;anchor:HTMLElement;key:string;context:()=>BoardHoverContext;loader?:TaskCardDetailLoader;pointer:boolean;focus:boolean;panel:boolean};
type Position={x:number;y:number;width:number;maxHeight:number};
const finite=(n:unknown):n is number=>typeof n==='number'&&Number.isFinite(n)&&n>=0;
const date=(ms:number,locale:Locale)=>new Date(ms).toLocaleString(locale,{hour12:false});
const duration=(ms:number)=>ms>=3600000?(ms/3600000).toFixed(2)+'h':ms>=120000?(ms/60000).toFixed(2)+'m':(ms/1000).toFixed(2)+'s';
const labels={pending:['等待','Waiting'],running:['进行中','Running'],done:['完成','Done'],invalidated:['失效','Invalidated'],failed:['失败','Failed']} as const;
function timestamp(lines:string[],label:string,value:number|undefined,locale:Locale){if(finite(value)&&value<=8.64e15)lines.push(label+' '+date(value,locale));}
function numeric(lines:string[],label:string,value:number|undefined,formatter=(n:number)=>String(n)){if(finite(value))lines.push(label+' '+formatter(value));}
function formatTodo(t:TodoRow,locale:Locale):HoverTodo {
 const en=locale==='en-US',times:string[]=[];
 timestamp(times,en?'Start':'开始',t.startMs,locale);timestamp(times,en?'End':'结束',t.endMs,locale);timestamp(times,en?'Invalidated':'失效',t.invalidatedMs,locale);
 numeric(times,en?'Elapsed':'历时',t.elapsedMs,duration);numeric(times,en?'Observed work':'已观测工作',t.effectiveWork?.measuredMs,duration);numeric(times,en?'Rounds':'轮次',t.rounds);numeric(times,en?'Tools':'工具',t.toolCalls);
 return {id:t.id,title:t.title,status:t.status,label:labels[t.status][en?1:0],times,reason:t.reason};
}
function findNode(context:BoardHoverContext,id:string):BoardNodeInput|undefined{
 const {projection:p}=context,nodes=p.nodes.filter(n=>n.id===id);if(nodes.length!==1)return;
 const n=nodes[0]!;
 if(n.task&&n.id==='task:'+n.task.id&&decodeTaskCardDetailQuery({projectId:p.projectId,generation:p.generation,revision:p.revision,taskId:n.task.id,taskRevision:n.task.taskRevision}))return n;
 if(n.coordinator&&n.id===p.coordinatorId&&n.id==='coordinator:'+n.coordinator.conversationId&&decodeCoordinatorSnapshot({projectId:p.projectId,generation:p.generation,viewRevision:p.revision,main:n.coordinator}))return n;
}
function identity(context:BoardHoverContext,nodeId:string):string|undefined{
 const n=findNode(context,nodeId);if(!n)return;
 const p=context.projection;
 return JSON.stringify([p.projectId,p.generation,p.revision,nodeId,n.task?.taskRevision??n.coordinator?.revision,n.task?.lastAttemptId??null,context.locale]);
}
function makeView(c:BoardHoverContext,n:BoardNodeInput,detail?:TaskCardDetail,unavailable=false):HoverView {
 const en=c.locale==='en-US',p=n.task?boardCardPresentation(n.task,c.projection,c.locale):boardCoordinatorPresentation(n.coordinator!,c.locale),task=n.task;
 const times:string[]=[];
 if(task){
  timestamp(times,en?'Started':'开始',task.times?.startedMs,c.locale);timestamp(times,en?'Ended':'结束',task.times?.endedMs,c.locale);timestamp(times,en?'Invalidated':'失效',task.times?.invalidatedMs,c.locale);
  numeric(times,en?'Observed work (partial)':'已观测工作（部分）',task.effectiveWork?.measuredMs,duration);
 }
 const metrics:HoverMetric[]=p.metrics.map(m=>({label:m.description,value:m.value,basis:m.basis==='turn'?(en?'Latest turn':'最近轮次'):m.basis==='observed'?(en?'Observed total':'累计观测'):(en?'Task':'任务')}));
 const x=task?.execution,turn=task?.latestTurn;
 const add=(label:string,value:number|undefined,basis:string)=>{if(finite(value))metrics.push({label,value:String(value),basis});};
 if(x){const basis=en?'Observed total':'累计观测';add(en?'Tool rounds':'工具轮次',x.toolRounds,basis);add(en?'Cache read tokens':'缓存读取Token',x.readCache,basis);add(en?'Cache write tokens':'缓存写入Token',x.writeCache,basis);times.push((en?'Recorded turns covered ':'记录轮次覆盖 ')+x.linkedPhysicalTurns+'/'+x.archivedPhysicalStarts);}
 else if(turn){const basis=en?'Latest turn':'最近轮次';add(en?'Cache read tokens':'缓存读取Token',turn.stats?.readCache,basis);add(en?'Cache write tokens':'缓存写入Token',turn.stats?.writeCache,basis);if(turn.toolCountsTruncated)times.push(en?'Tool counts partial':'工具记录不完整');}
 const todos=(detail?.todos??n.coordinator?.todos??[]).map(t=>formatTodo(t,c.locale));
 const title=task?taskDisplayTitle(task.title,task.permanentTitle):n.coordinator!.title??n.coordinator!.name;
 return {nodeId:n.id,title,originalTitle:task&&title!==task.title?task.title:undefined,status:p.status,agent:p.agentName,summary:p.summary,
  count:p.todoCount,times,metrics,todos,
  ...(detail?.hasMore?{partial:(en?'Retained records ':'已读取记录 ')+detail.todos.length+'/'+detail.total}:{}),
  ...(task&&!detail?{unavailable:unavailable?(en?'Checklist details unavailable':'无法读取具体进度'):(en?'Checklist details not available':'未提供具体进度')}:{}),
 };
}
let sequence=0;
/** Scope-bound presentation only: no capability, dispatch or mutation authority. */
@Injectable()
export class BoardHoverDetailStore{
 readonly id='research-board-hover-'+(++sequence);
 private active?:Active;private timer?:ReturnType<typeof setTimeout>;private leave?:ReturnType<typeof setTimeout>;private pending?:AbortController;private cache=new Map<string,TaskCardDetail>();private retired=false;private previous?:{scope:string;loader?:TaskCardDetailLoader};
 private readonly current=signal<HoverView|null>(null);readonly view=this.current.asReadonly();
 private readonly placement=signal<Position>({x:8,y:8,width:0,maxHeight:0});readonly position=this.placement.asReadonly();
 private readonly anchorState=signal<HTMLElement|null>(null);readonly anchor=this.anchorState.asReadonly();
 constructor(){inject(DestroyRef).onDestroy(()=>{this.retired=true;this.close();this.cache.clear()});}
 update(c:BoardHoverContext){
  const p=c.projection,scope=JSON.stringify([p.projectId,p.generation,p.revision,c.locale]),previous=this.previous;
  if(previous&&(previous.scope!==scope||previous.loader!==c.loadDetails)){this.close();this.cache.clear();}
  this.previous={scope,loader:c.loadDetails};
  const a=this.active;if(a&&(identity(c,a.nodeId)!==a.key||a.loader!==c.loadDetails)){this.close();this.cache.clear();}
 }
 enter(nodeId:string,anchor:HTMLElement,source:'pointer'|'focus',context:()=>BoardHoverContext){
  const c=context();this.update(c);const key=identity(c,nodeId);if(this.retired||!key||!anchor.isConnected)return;
  this.clearLeave();
  if(this.active?.anchor===anchor&&this.active.key===key){this.active[source]=true;return;}
  this.close();const a:Active={nodeId,anchor,key,context,loader:c.loadDetails,pointer:source==='pointer',focus:source==='focus',panel:false};this.active=a;
  this.timer=setTimeout(()=>{this.timer=undefined;void this.open(a)},220);
 }
 leaveAnchor(anchor:HTMLElement,source:'pointer'|'focus'){if(this.active?.anchor!==anchor)return;this.active[source]=false;this.scheduleClose();}
 panelEnter(){if(this.active){this.active.panel=true;this.clearLeave();}}
 panelLeave(){if(this.active){this.active.panel=false;this.scheduleClose();}}
 detach(anchor:HTMLElement){if(this.active?.anchor===anchor)this.close();}
 dismissAnchor(anchor:HTMLElement){if(this.active?.anchor!==anchor)return false;this.close();return true;}
 private clearLeave(){if(this.leave!==undefined){clearTimeout(this.leave);this.leave=undefined;}}
 private scheduleClose(){this.clearLeave();const a=this.active;if(a&&!a.pointer&&!a.focus&&!a.panel)this.leave=setTimeout(()=>{if(this.active===a&&!a.pointer&&!a.focus&&!a.panel)this.close()},140);}
 private valid(a:Active){return !this.retired&&this.active===a&&a.anchor.isConnected&&identity(a.context(),a.nodeId)===a.key&&a.context().loadDetails===a.loader;}
 private async open(a:Active){
  if(!this.valid(a))return;const c=a.context(),n=findNode(c,a.nodeId)!;
  if(!n.task||!c.loadDetails){this.show(a,makeView(c,n));return;}
  const q=decodeTaskCardDetailQuery({projectId:c.projection.projectId,generation:c.projection.generation,revision:c.projection.revision,taskId:n.task.id,taskRevision:n.task.taskRevision});
  if(!q)return;
  const loader=c.loadDetails;let detail=this.cache.get(a.key);
  if(!detail){
   const abort=new AbortController();this.pending=abort;
   try{const raw=await loader(q,abort.signal);if(abort.signal.aborted||!this.valid(a)||a.context().loadDetails!==loader)return;
    detail=decodeTaskCardDetail(raw,q);if(detail){this.cache.set(a.key,detail);while(this.cache.size>24)this.cache.delete(this.cache.keys().next().value!);}
   }catch{if(abort.signal.aborted||!this.valid(a)||a.context().loadDetails!==loader)return;}
   finally{if(this.pending===abort)this.pending=undefined;}
  }
  if(this.valid(a)&&a.context().loadDetails===loader)this.show(a,makeView(a.context(),findNode(a.context(),a.nodeId)!,detail,!detail));
 }
 private show(a:Active,v:HoverView){if(!this.valid(a))return;this.anchorState.set(a.anchor);this.reposition();this.current.set(v);}
 reposition(height?:number){
  const a=this.active;if(!a)return;const r=a.anchor.getBoundingClientRect(),doc=a.anchor.ownerDocument,W=doc.documentElement.clientWidth||doc.defaultView?.innerWidth||0,H=doc.documentElement.clientHeight||doc.defaultView?.innerHeight||0;
  const width=Math.min(340,Math.max(0,W-16)),maxHeight=Math.min(420,Math.max(0,H-16)),right=r.right+8,left=r.left-8-width,x=right+width<=W-8?right:left>=8?left:Math.max(8,Math.min(W-width-8,r.left)),y=Math.max(8,Math.min(H-Math.min(height??maxHeight,maxHeight)-8,r.top));
  const old=this.placement();if(old.x!==x||old.y!==y||old.width!==width||old.maxHeight!==maxHeight)this.placement.set({x,y,width,maxHeight});
 }
 close(){this.active=undefined;if(this.timer!==undefined){clearTimeout(this.timer);this.timer=undefined;}this.clearLeave();this.pending?.abort();this.pending=undefined;this.current.set(null);this.anchorState.set(null);}
}
