/** Actual retained owner-visible main conversation. No hidden prompt, tool
 * payload, API key, model-auth data, raw session identity or author inference. */
export interface HistoryMetrics {read?:number;write?:number;readCache?:number;writeCache?:number;inputTotal?:number;observedModelCalls:number;averageTps?:number;peakTps?:number;rpm?:number;cacheHitPercent?:number}
export interface CoordinatorHistoryTurn {index:number;startedMs:number;endedMs?:number;outcome?:'completed'|'cancelled'|'failed'|'interrupted';profileName:string;userText:string;assistantText?:string;sourceTruncated?:true;model?:string;metrics?:HistoryMetrics}
export interface CoordinatorHistorySnapshot {projectId:string;generation:string;viewRevision:number;conversationId:string;mainRevision:string;availability:'available'|'missing'|'unavailable';totalTurns:number;turns:CoordinatorHistoryTurn[];hasMore:boolean}
export interface TaskHistorySnapshot {projectId:string;generation:string;viewRevision:number;taskId:string;attemptId:string;claimRevision:string;availability:'available'|'missing'|'unavailable';totalTurns:number;turns:CoordinatorHistoryTurn[];hasMore:boolean}
const obj=(v:unknown):v is Record<string,unknown>=>!!v&&typeof v==='object'&&!Array.isArray(v);
const only=(v:unknown,keys:string[]):v is Record<string,unknown>=>obj(v)&&Object.keys(v).every(k=>keys.includes(k));
const uuid=(v:unknown):v is string=>typeof v==='string'&&v!=='00000000-0000-0000-0000-000000000000'&&/^[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}$/.test(v);
const decimal=(v:unknown):v is string=>typeof v==='string'&&/^[1-9][0-9]{0,19}$/.test(v)&&BigInt(v)<=18446744073709551615n;
const uint=(v:unknown):v is number=>typeof v==='number'&&Number.isSafeInteger(v)&&v>=0;
const positive=(v:unknown):v is number=>uint(v)&&v>0;
const time=(v:unknown):v is number=>positive(v)&&v<=8640000000000000;
const finite=(v:unknown):v is number=>typeof v==='number'&&Number.isFinite(v)&&v>=0;
const opt=(v:unknown,f:(x:unknown)=>boolean)=>v===undefined||f(v);
const safeLabel=(v:unknown):v is string=>typeof v==='string'&&v.length>0&&Array.from(v).length<=256&&!/[\u0000-\u001f\u007f-\u009f]/u.test(v);
export const MAX_HISTORY_TEXT_BYTES=131072;
export function decodeCoordinatorHistory(v:unknown):CoordinatorHistorySnapshot|undefined{
 if(!only(v,['projectId','generation','viewRevision','conversationId','mainRevision','availability','totalTurns','turns','hasMore'])||!uuid(v.projectId)||!uuid(v.conversationId)||v.projectId===v.conversationId||!decimal(v.generation)||!positive(v.viewRevision)||!decimal(v.mainRevision)||BigInt(v.mainRevision)>BigInt(v.viewRevision))return;
 const body=decodeHistoryContent(v);return body?{projectId:v.projectId,generation:v.generation,viewRevision:v.viewRevision,conversationId:v.conversationId,mainRevision:v.mainRevision,...body}:undefined;
}
export function decodeTaskHistory(v:unknown):TaskHistorySnapshot|undefined{
 if(!only(v,['projectId','generation','viewRevision','taskId','attemptId','claimRevision','availability','totalTurns','turns','hasMore'])||!uuid(v.projectId)||!uuid(v.taskId)||!uuid(v.attemptId)||v.projectId===v.taskId||v.taskId===v.attemptId||v.projectId===v.attemptId||!decimal(v.generation)||!positive(v.viewRevision)||!decimal(v.claimRevision)||BigInt(v.claimRevision)>BigInt(v.viewRevision))return;
 const body=decodeHistoryContent(v);return body&&(!body.turns.some(turn=>turn.endedMs===undefined||turn.outcome===undefined||turn.assistantText===undefined))&&(body.availability!=='available'||body.totalTurns>=1&&body.totalTurns<=1024)?{projectId:v.projectId,generation:v.generation,viewRevision:v.viewRevision,taskId:v.taskId,attemptId:v.attemptId,claimRevision:v.claimRevision,...body}:undefined;
}
type Content=Pick<CoordinatorHistorySnapshot,'availability'|'totalTurns'|'turns'|'hasMore'>;
function decodeHistoryContent(v:Record<string,unknown>):Content|undefined{
 if(typeof v.availability!=='string'||!['available','missing','unavailable'].includes(v.availability)||!uint(v.totalTurns)||!Array.isArray(v.turns)||v.turns.length>128||v.turns.length>v.totalTurns||typeof v.hasMore!=='boolean'||v.hasMore!==(v.turns.length<v.totalTurns)||v.availability!=='available'&&(v.totalTurns!==0||v.turns.length!==0||v.hasMore))return;
 const result:CoordinatorHistoryTurn[]=[];const encoder=new TextEncoder();let bytes=0;
 const message=(x:unknown):x is string=>typeof x==='string'&&!x.includes('\0')&&x.length<=MAX_HISTORY_TEXT_BYTES;
 for(const turn of v.turns){
  if(!only(turn,['index','startedMs','endedMs','outcome','profileName','userText','assistantText','sourceTruncated','model','metrics'])||turn.index!==result.length||!time(turn.startedMs)||!opt(turn.endedMs,time)||turn.endedMs!==undefined&&Number(turn.endedMs)<turn.startedMs||(turn.endedMs!==undefined)!==(turn.outcome!==undefined)||!opt(turn.outcome,x=>typeof x==='string'&&['completed','cancelled','failed','interrupted'].includes(x))||!safeLabel(turn.profileName)||!message(turn.userText)||!opt(turn.assistantText,message)||(turn.endedMs!==undefined)!==(turn.assistantText!==undefined)||turn.sourceTruncated!==undefined&&(turn.sourceTruncated!==true||turn.assistantText===undefined)||!opt(turn.model,safeLabel)||turn.model!==undefined&&turn.metrics===undefined)return;
  if(turn.metrics!==undefined){const m=turn.metrics;if(!only(m,['read','write','readCache','writeCache','inputTotal','observedModelCalls','averageTps','peakTps','rpm','cacheHitPercent'])||turn.assistantText===undefined||!uint(m.observedModelCalls)||!['read','write','readCache','writeCache','inputTotal'].every(k=>opt(m[k],uint))||!['averageTps','peakTps','rpm'].every(k=>opt(m[k],finite))||!opt(m.cacheHitPercent,x=>finite(x)&&x<=100))return}
  bytes+=encoder.encode(turn.userText).length+encoder.encode((turn.assistantText as string|undefined)??'').length;if(bytes>MAX_HISTORY_TEXT_BYTES)return;
  result.push(turn as unknown as CoordinatorHistoryTurn)
 }
 return {availability:v.availability as Content['availability'],totalTurns:v.totalTurns,turns:result,hasMore:v.hasMore};
}
