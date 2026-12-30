/** Exact read-only structural scheduler receipts (RPC 75), not transcript or
 * model/tool messages. No actor is inferred from task context. */
import type {BoardGraphProjection,BoardMountTrack} from './research-board-shell.js';
import {ProjectedConveyor} from './projected-conveyor.js';
import type {ActualSource,StreamRect} from './two-phase-conveyor.js';
export interface BoardEvent {sequence:string;timeMs:number;kind:number;taskId:string;attemptId?:string;parentTaskId?:string;parentAttemptId?:string;todoId?:string;taskStatus?:number;todoStatus?:number}
export interface BoardEventBatch {projectId:string;generation:string;revision:number;afterSequence:string;highWaterSequence:string;discardedThrough:string;historyGap:boolean;events:BoardEvent[]}
export interface BoardStreamRecord {id:string;taskId:string;timeMs:number;title?:string;text:string;sourceTaskId?:string}
const obj=(x:unknown):x is Record<string,unknown>=>typeof x==='object'&&x!==null&&!Array.isArray(x);
const uuid=(s:unknown):s is string=>typeof s==='string'&&/^[a-f0-9]{8}-(?:[a-f0-9]{4}-){3}[a-f0-9]{12}$/.test(s)&&s!=='00000000-0000-0000-0000-000000000000';
export const boardSequence=(v:unknown):v is string=>typeof v==='string'&&/^(?:0|[1-9][0-9]{0,19})$/.test(v)&&BigInt(v)<=18446744073709551615n;
const integer=(v:unknown,min:number,max:number):v is number=>typeof v==='number'&&Number.isSafeInteger(v)&&v>=min&&v<=max;
const eventKeys=['sequence','timeMs','kind','taskId','attemptId','parentTaskId','parentAttemptId','todoId','taskStatus','todoStatus'];
export function decodeBoardEventBatch(raw:unknown):BoardEventBatch|undefined{
 if(!obj(raw)||Object.keys(raw).sort().join('|')!==['projectId','generation','revision','afterSequence','highWaterSequence','discardedThrough','historyGap','events'].sort().join('|')||!uuid(raw.projectId)||!boardSequence(raw.generation)||raw.generation==='0'||!integer(raw.revision,1,Number.MAX_SAFE_INTEGER)||!boardSequence(raw.afterSequence)||!boardSequence(raw.highWaterSequence)||!boardSequence(raw.discardedThrough)||typeof raw.historyGap!=='boolean'||!Array.isArray(raw.events)||raw.events.length>4096)return;
 const after=BigInt(raw.afterSequence),high=BigInt(raw.highWaterSequence),discarded=BigInt(raw.discardedThrough);if(after>high||discarded>high||raw.historyGap!==(after<discarded))return;
 let previous=after>discarded?after:discarded;const events:BoardEvent[]=[];
 for(const e of raw.events){if(!obj(e)||Object.keys(e).some(x=>!eventKeys.includes(x))||!boardSequence(e.sequence)||BigInt(e.sequence)<=previous||BigInt(e.sequence)>high||!integer(e.timeMs,1,8_640_000_000_000_000)||!integer(e.kind,1,14)||!uuid(e.taskId)||['attemptId','parentTaskId','parentAttemptId','todoId'].some(k=>e[k]!==undefined&&!uuid(e[k]))||e.taskStatus!==undefined&&!integer(e.taskStatus,1,8)||e.todoStatus!==undefined&&!integer(e.todoStatus,1,4))return;
  const kind=e.kind,delegated=kind===2,todo=[11,12,13].includes(kind),attemptRequired=[4,5,6,10,14].includes(kind),taskStatus=[1,2,4,5,6,8,9,10].includes(kind);
  if((e.parentTaskId!==undefined)!==delegated||(e.parentAttemptId!==undefined)!==delegated||delegated&&e.parentTaskId===e.taskId||(e.todoId!==undefined)!==todo||attemptRequired&&e.attemptId===undefined||!attemptRequired&&!todo&&e.attemptId!==undefined||(e.taskStatus!==undefined)!==taskStatus||(e.todoStatus!==undefined)!==[11,12].includes(kind))return;
  if(([1,2,9].includes(kind)&&e.taskStatus!==1)||(kind===4&&e.taskStatus!==2)||(kind===5&&e.taskStatus!==3)||(kind===8&&e.taskStatus!==8)||(kind===10&&e.taskStatus!==7)||(kind===6&&![4,5,6,7].includes(e.taskStatus as number))||(kind===11&&e.todoStatus!==1))return;
  previous=BigInt(e.sequence);events.push({sequence:e.sequence,timeMs:e.timeMs,kind:e.kind,taskId:e.taskId,...(e.attemptId?{attemptId:e.attemptId as string}:{}),...(e.parentTaskId?{parentTaskId:e.parentTaskId as string}:{}),...(e.parentAttemptId?{parentAttemptId:e.parentAttemptId as string}:{}),...(e.todoId?{todoId:e.todoId as string}:{}),...(e.taskStatus!==undefined?{taskStatus:e.taskStatus as number}:{}),...(e.todoStatus!==undefined?{todoStatus:e.todoStatus as number}:{})});}
 return {projectId:raw.projectId,generation:raw.generation,revision:raw.revision,afterSequence:raw.afterSequence,highWaterSequence:raw.highWaterSequence,discardedThrough:raw.discardedThrough,historyGap:raw.historyGap,events};
}
const labelsZH=['','创建任务','分派子任务','分配代理','领取任务','任务开始','任务结束','请求取消','任务失效','重试任务','恢复任务','新增进度项','进度变更','进度项重命名','任务生命周期'];
const labelsEN=['','Task created','Child delegated','Agent assigned','Task claimed','Task started','Task finished','Cancellation requested','Task invalidated','Task retried','Task recovered','Progress item added','Progress changed','Progress item renamed','Task lifecycle'];
const taskZH=['','等待','已领取','进行中','完成','失败','取消','中断','失效'],taskEN=['','Waiting','Claimed','Running','Completed','Failed','Cancelled','Interrupted','Invalidated'];
const todoZH=['','等待','进行中','完成','失效'],todoEN=['','Waiting','Running','Completed','Invalidated'];
export function projectBoardEvents(batch:BoardEventBatch,view:BoardGraphProjection,locale:'zh-CN'|'en-US'):BoardStreamRecord[]|undefined{
 if(batch.projectId!==view.projectId||batch.generation!==view.generation||batch.revision!==view.revision)return;
 const rows=new Map(view.nodes.map(node=>[node.task.id,node.task])),en=locale==='en-US';
 return batch.events.map(e=>{const task=rows.get(e.taskId),state=e.todoStatus!==undefined?(en?todoEN:todoZH)[e.todoStatus]:e.taskStatus!==undefined?(en?taskEN:taskZH)[e.taskStatus]:undefined,label=(en?labelsEN:labelsZH)[e.kind]??'';const provenSource=!!task; /* exact scoped affected-task context, not an actor or sender */return {id:'scheduler:'+batch.projectId+':'+e.sequence,taskId:e.taskId,timeMs:e.timeMs,title:task?.title,text:label+(state?' · '+state:''),...(provenSource?{sourceTaskId:e.taskId}:{})};});
}
const rect=(r:DOMRectReadOnly):StreamRect=>({left:r.left,top:r.top,width:r.width,height:r.height});
/** Render only verified structural record context, never a fabricated sender
 * or unknown role. Actual matching task card provides a visual origin. */
export function createBoardTrackMount(currentGraph:()=>HTMLElement|undefined,locale:()=> 'zh-CN'|'en-US'):BoardMountTrack<BoardStreamRecord>{
 return track=>new ProjectedConveyor(track,{
  renderRow(record){const doc=track.ownerDocument,row=doc.createElement('div'),time=doc.createElement('time'),name=doc.createElement('span'),text=doc.createElement('span');time.dateTime=new Date(record.timeMs).toISOString();time.textContent=new Intl.DateTimeFormat(locale(),{hour:'2-digit',minute:'2-digit',second:'2-digit',hour12:false}).format(record.timeMs);name.className='research-board-log-name';if(record.title){name.textContent=record.title;name.title=record.title;}text.className='research-board-log-text';text.textContent=record.text;text.title=record.text;row.append(time,name,text);return row},
  measure(){const view=track.ownerDocument.defaultView!,outer=track.closest<HTMLElement>('.research-board-log')??track,bounds=outer.getBoundingClientRect(),tr=track.getBoundingClientRect(),outerStyle=view.getComputedStyle(outer),style=view.getComputedStyle(track);const gap=Number.parseFloat(outerStyle.paddingBottom)||0,left=Number.parseFloat(style.paddingLeft)||0,right=Number.parseFloat(style.paddingRight)||0;const contentWidth=Math.max(0,track.clientWidth-left-right),contentLeft=tr.left+track.clientLeft+left,contentTop=tr.top+track.clientTop;const height=track.clientHeight;return {height,plane:{left:bounds.left,top:bounds.top,width:bounds.width,height:Math.max(0,bounds.height-gap)},metrics:{planeWidth:bounds.width,planeHeight:Math.max(0,bounds.height-gap),contentWidth,centerOffset:contentLeft+contentWidth/2-bounds.left-bounds.width/2,topOffset:contentTop-bounds.top}}},
  source(record):ActualSource|undefined{const graph=currentGraph();if(!graph?.isConnected||!record.id||!uuid(record.sourceTaskId)||record.sourceTaskId!==record.taskId)return;const card=[...graph.querySelectorAll<HTMLElement>('[data-board-node]')].find(n=>n.dataset.boardNode==='task:'+record.taskId);if(!card?.isConnected)return;const a=rect(card.getBoundingClientRect()),g=rect(graph.getBoundingClientRect()),doc=graph.ownerDocument,viewport={left:0,top:0,width:doc.documentElement.clientWidth,height:doc.documentElement.clientHeight},x=a.left+a.width/2,y=a.top+a.height-4;if(a.width<8||a.height<8||x-4<g.left||x+4>g.left+g.width||y-4<g.top||y+4>g.top+g.height||x-4<0||x+4>viewport.width||y-4<0||y+4>viewport.height)return;return {eventKey:record.id,card:a,graph:g,viewport};}
 });
}
