/** Narrow closed read-only card detail contract. No raw task prompts,
 * filesystem paths, transcript text, execution/selection authority or wire
 * cursor can enter the browser/VS Code view through this capability. */
import type {TodoRow} from './contracts.js';
export interface TaskCardDetailQuery {projectId:string;generation:string;revision:number;taskId:string;taskRevision?:string}
export interface TaskCardDetail {projectId:string;generation:string;revision:number;taskId:string;taskRevision:string;total:number;hasMore:boolean;todos:TodoRow[]}
export type TaskCardDetailLoader=(query:TaskCardDetailQuery,signal:AbortSignal)=>Promise<TaskCardDetail|undefined>;
export interface TaskCardDetailRequest {version:1;type:'research.task-card-details.request';requestId:string;query:TaskCardDetailQuery}
export interface TaskCardDetailReply {version:1;type:'research.task-card-details.response';requestId:string;detail:TaskCardDetail}
const record=(x:unknown):x is Record<string,unknown>=>!!x&&typeof x==='object'&&!Array.isArray(x);
const only=(x:Record<string,unknown>,keys:readonly string[])=>Object.keys(x).every(k=>keys.includes(k));
const uuid=(v:unknown):v is string=>typeof v==='string'&&/^[0-9a-f]{8}-(?:[0-9a-f]{4}-){3}[0-9a-f]{12}$/.test(v)&&v!=='00000000-0000-0000-0000-000000000000';
const decimal=(v:unknown):v is string=>typeof v==='string'&&/^[1-9][0-9]{0,19}$/.test(v)&&BigInt(v)<=18446744073709551615n;
const uint=(v:unknown):v is number=>typeof v==='number'&&Number.isSafeInteger(v)&&v>=0;
const time=(v:unknown):v is number=>uint(v)&&v<=8.64e15;
const text=(v:unknown):v is string=>typeof v==='string'&&v.length<=4096&&!v.includes('\0');
const requestId=(v:unknown):v is string=>typeof v==='string'&&/^[A-Za-z0-9_.:-]{1,128}$/.test(v);
export function decodeTaskCardDetailQuery(x:unknown):TaskCardDetailQuery|undefined{
 if(!record(x)||!only(x,['projectId','generation','revision','taskId','taskRevision'])||!uuid(x.projectId)||!decimal(x.generation)||!uint(x.revision)||x.revision<1||!uuid(x.taskId)||x.taskId===x.projectId||x.taskRevision!==undefined&&!decimal(x.taskRevision))return;
 return {projectId:x.projectId,generation:x.generation,revision:x.revision,taskId:x.taskId,...(x.taskRevision?{taskRevision:x.taskRevision}:{})};
}
function work(w:unknown){return record(w)&&only(w,['coverage','measuredMs','observedIntervals','clockEpochs','agentTimeUnknown'])&&(w.coverage==='unknown'||w.coverage==='partial')&&(w.measuredMs===undefined||w.coverage==='partial'&&uint(w.measuredMs))&&uint(w.observedIntervals)&&uint(w.clockEpochs)&&typeof w.agentTimeUnknown==='boolean';}
function row(x:unknown):x is TodoRow{return record(x)&&only(x,['id','title','status','startMs','endMs','invalidatedMs','reason','effectiveWork','elapsedMs','toolCalls','rounds'])&&uuid(x.id)&&text(x.title)&&['pending','running','done','invalidated','failed'].includes(String(x.status))&&typeof x.status==='string'&&['startMs','endMs','invalidatedMs'].every(k=>x[k]===undefined||time(x[k]))&&['elapsedMs','toolCalls','rounds'].every(k=>x[k]===undefined||uint(x[k]))&&(x.reason===undefined||text(x.reason))&&(x.effectiveWork===undefined||work(x.effectiveWork));}
export function decodeTaskCardDetail(x:unknown,expected?:TaskCardDetailQuery):TaskCardDetail|undefined{
 if(!record(x)||!only(x,['projectId','generation','revision','taskId','taskRevision','total','hasMore','todos']))return;
 const q=decodeTaskCardDetailQuery({projectId:x.projectId,generation:x.generation,revision:x.revision,taskId:x.taskId,taskRevision:x.taskRevision});
 if(!q||!q.taskRevision||!uint(x.total)||x.total>256||!Array.isArray(x.todos)||x.todos.length>256||x.todos.length>x.total||x.hasMore!==(x.todos.length<x.total)||!x.todos.every(row)||new Set(x.todos.map(t=>t.id)).size!==x.todos.length)return;
 if(expected&&(q.projectId!==expected.projectId||q.generation!==expected.generation||q.revision!==expected.revision||q.taskId!==expected.taskId||expected.taskRevision!==undefined&&q.taskRevision!==expected.taskRevision))return;
 return {...q,taskRevision:q.taskRevision,total:x.total,hasMore:x.hasMore,todos:x.todos.map(t=>({...t,...(t.effectiveWork?{effectiveWork:{...t.effectiveWork}}:{})}))};
}
export function decodeTaskCardDetailRequest(x:unknown):TaskCardDetailRequest|undefined{if(!record(x)||!only(x,['version','type','requestId','query'])||x.version!==1||x.type!=='research.task-card-details.request'||!requestId(x.requestId))return;const query=decodeTaskCardDetailQuery(x.query);return query?{version:1,type:'research.task-card-details.request',requestId:x.requestId,query}:undefined;}
export function decodeTaskCardDetailReply(x:unknown,expected?:TaskCardDetailRequest):TaskCardDetailReply|undefined{if(!record(x)||!only(x,['version','type','requestId','detail'])||x.version!==1||x.type!=='research.task-card-details.response'||!requestId(x.requestId)||expected&&expected.requestId!==x.requestId)return;const detail=decodeTaskCardDetail(x.detail,expected?.query);return detail?{version:1,type:'research.task-card-details.response',requestId:x.requestId,detail}:undefined;}
