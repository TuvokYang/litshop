/** Actual retained owner-visible main conversation. No hidden prompt, tool
 * payload, API key, model-auth data, raw session identity or author inference. */
import type {RecordedTurn,ToolCounts} from "./contracts.js";
export interface HistoryMetrics {read?:number;write?:number;readCache?:number;writeCache?:number;inputTotal?:number;observedModelCalls:number;averageTps?:number;peakTps?:number;rpm?:number;cacheHitPercent?:number;tokenBasis?:RecordedTurn['tokenBasis'];providerTools?:ToolCounts;nativeTools?:ToolCounts;toolRounds?:number;toolCountsTruncated?:boolean;elapsedMs?:number}
export interface CoordinatorHistoryTurn {index:number;startedMs:number;endedMs?:number;outcome?:'completed'|'cancelled'|'failed'|'interrupted'|'cancelled_before_dispatch';profileName:string;userText:string;assistantText?:string;sourceTruncated?:true;model?:string;metrics?:HistoryMetrics}
export interface CoordinatorHistorySnapshot {projectId:string;generation:string;viewRevision:number;conversationId:string;mainRevision:string;availability:'available'|'missing'|'unavailable';totalTurns:number;turns:CoordinatorHistoryTurn[];hasMore:boolean}
export interface TaskCompletionSnapshot {toolName:'complete';journalSequence:string;committedMs:number;outcome:'completed'|'failed'|'blocked';report:string;checklist:{item:string;done:boolean}[];dependencies:{id:string;resolved:boolean}[];duplicateTurnIndex?:number;actualTiming?:{startedMs:number;endedMs:number;elapsedMs:number}}
export interface TaskHistorySnapshot {projectId:string;generation:string;viewRevision:number;taskId:string;attemptId:string;claimRevision:string;availability:'available'|'missing'|'unavailable';totalTurns:number;turns:CoordinatorHistoryTurn[];hasMore:boolean;completion?:TaskCompletionSnapshot}
const obj=(v:unknown):v is Record<string,unknown>=>!!v&&typeof v==='object'&&!Array.isArray(v);
const only=(v:unknown,keys:string[]):v is Record<string,unknown>=>obj(v)&&Object.keys(v).every(k=>keys.includes(k));
const uuid=(v:unknown):v is string=>typeof v==='string'&&v!=='00000000-0000-0000-0000-000000000000'&&/^[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}$/.test(v);
const decimal=(v:unknown):v is string=>typeof v==='string'&&/^[1-9][0-9]{0,19}$/.test(v)&&BigInt(v)<=18446744073709551615n;
const uint=(v:unknown):v is number=>typeof v==='number'&&Number.isSafeInteger(v)&&v>=0;
const positive=(v:unknown):v is number=>uint(v)&&v>0;
const time=(v:unknown):v is number=>positive(v)&&v<=8640000000000000;
const finite=(v:unknown):v is number=>typeof v==='number'&&Number.isFinite(v)&&v>=0;
const opt=(v:unknown,f:(x:unknown)=>boolean)=>v===undefined||f(v);
const tools=(v:unknown):v is ToolCounts=>only(v,['started','completed','failed','denied','unresolved'])&&['started','completed','failed','denied','unresolved'].every(k=>uint(v[k]));
const tokenBasis=(v:unknown)=>typeof v==='string'&&['provider_turn','observed_model_calls','legacy_response_unknown_scope','unreported'].includes(v);
const safeLabel=(v:unknown):v is string=>typeof v==='string'&&v.length>0&&Array.from(v).length<=256&&!/[\u0000-\u001f\u007f-\u009f]/u.test(v);
export const MAX_HISTORY_TEXT_BYTES=131072;
export function decodeCoordinatorHistory(v:unknown):CoordinatorHistorySnapshot|undefined{
 if(!only(v,['projectId','generation','viewRevision','conversationId','mainRevision','availability','totalTurns','turns','hasMore'])||!uuid(v.projectId)||!uuid(v.conversationId)||v.projectId===v.conversationId||!decimal(v.generation)||!positive(v.viewRevision)||!decimal(v.mainRevision)||BigInt(v.mainRevision)>BigInt(v.viewRevision))return;
 const body=decodeHistoryContent(v);return body?{projectId:v.projectId,generation:v.generation,viewRevision:v.viewRevision,conversationId:v.conversationId,mainRevision:v.mainRevision,...body}:undefined;
}
export function decodeTaskHistory(v:unknown):TaskHistorySnapshot|undefined{
 if(!only(v,['projectId','generation','viewRevision','taskId','attemptId','claimRevision','availability','totalTurns','turns','hasMore','completion'])||!uuid(v.projectId)||!uuid(v.taskId)||!uuid(v.attemptId)||v.projectId===v.taskId||v.taskId===v.attemptId||v.projectId===v.attemptId||!decimal(v.generation)||!positive(v.viewRevision)||!decimal(v.claimRevision)||BigInt(v.claimRevision)>BigInt(v.viewRevision))return;
 const body=decodeHistoryContent(v);if(!body||body.turns.some(turn=>turn.endedMs===undefined||turn.outcome===undefined||turn.assistantText===undefined)||body.availability==='available'&&(body.totalTurns<1||body.totalTurns>1024))return;
 const completion=v.completion===undefined?undefined:decodeCompletion(v.completion,body);
 if(v.completion!==undefined&&!completion)return;
 return {projectId:v.projectId,generation:v.generation,viewRevision:v.viewRevision,taskId:v.taskId,attemptId:v.attemptId,claimRevision:v.claimRevision,...body,...(completion?{completion}:{})};

}
type Content=Pick<CoordinatorHistorySnapshot,'availability'|'totalTurns'|'turns'|'hasMore'>;
const completionText=(v:unknown,max:number):v is string=>typeof v==='string'&&v.trim().length>0&&new TextEncoder().encode(v).length<=max&&!/[\u0000-\u0008\u000b-\u001f\u007f-\u009f]/u.test(v);
function decodeCompletion(v:unknown,body:Content):TaskCompletionSnapshot|undefined{
 if(!only(v,['toolName','journalSequence','committedMs','outcome','report','checklist','dependencies','duplicateTurnIndex','actualTiming'])||v.toolName!=='complete'||!decimal(v.journalSequence)||!time(v.committedMs)||typeof v.outcome!=='string'||!['completed','failed','blocked'].includes(v.outcome)||!completionText(v.report,8192)||!Array.isArray(v.checklist)||v.checklist.length>32||!Array.isArray(v.dependencies)||v.dependencies.length>32)return;
 const checklist=new Set<string>(),deps=new Set<string>();
 for(const item of v.checklist){if(!only(item,['item','done'])||!completionText(item.item,512)||typeof item.done!=='boolean'||checklist.has(item.item))return;checklist.add(item.item)}
 for(const dep of v.dependencies){if(!only(dep,['id','resolved'])||typeof dep.id!=='string'||!/^[A-Za-z0-9_-]{1,128}$/.test(dep.id)||typeof dep.resolved!=='boolean'||deps.has(dep.id))return;deps.add(dep.id)}
 if(v.outcome==='completed'&&(v.checklist.some(t=>t.done!==true)||v.dependencies.some(d=>d.resolved!==true)))return;
 if(v.actualTiming!==undefined&&(!only(v.actualTiming,['startedMs','endedMs','elapsedMs'])||!time(v.actualTiming.startedMs)||!time(v.actualTiming.endedMs)||v.actualTiming.endedMs<v.actualTiming.startedMs||!uint(v.actualTiming.elapsedMs)||body.availability!=='available'))return;
 if(v.duplicateTurnIndex!==undefined){
  if(!uint(v.duplicateTurnIndex)||body.availability!=='available')return;
  const turn=body.turns.find(t=>t.index===v.duplicateTurnIndex);
  // Duplicate witness is mapped by the verified native adapter. Even then
  // require one exact fully loaded untruncated terminal response—not a
  // substring, normalized text, or a guessed report from arbitrary output.
  if(!turn||turn.sourceTruncated||turn.endedMs===undefined||turn.assistantText!==v.report||body.turns.filter(t=>t.assistantText===v.report).length!==1)return;
 }
 return v as unknown as TaskCompletionSnapshot;
}
function decodeHistoryContent(v:Record<string,unknown>):Content|undefined{
 if(typeof v.availability!=='string'||!['available','missing','unavailable'].includes(v.availability)||!uint(v.totalTurns)||!Array.isArray(v.turns)||v.turns.length>128||v.turns.length>v.totalTurns||typeof v.hasMore!=='boolean'||v.hasMore!==(v.turns.length<v.totalTurns)||v.availability!=='available'&&(v.totalTurns!==0||v.turns.length!==0||v.hasMore))return;
 const result:CoordinatorHistoryTurn[]=[];const encoder=new TextEncoder();let bytes=0;
 const message=(x:unknown):x is string=>typeof x==='string'&&!x.includes('\0')&&x.length<=MAX_HISTORY_TEXT_BYTES;
 for(const turn of v.turns){
  if(!only(turn,['index','startedMs','endedMs','outcome','profileName','userText','assistantText','sourceTruncated','model','metrics'])||turn.index!==result.length||!time(turn.startedMs)||!opt(turn.endedMs,time)||turn.endedMs!==undefined&&Number(turn.endedMs)<turn.startedMs||(turn.endedMs!==undefined)!==(turn.outcome!==undefined)||!opt(turn.outcome,x=>typeof x==='string'&&['completed','cancelled','failed','interrupted','cancelled_before_dispatch'].includes(x))||!safeLabel(turn.profileName)||!message(turn.userText)||!opt(turn.assistantText,message)||(turn.endedMs!==undefined)!==(turn.assistantText!==undefined)||turn.sourceTruncated!==undefined&&(turn.sourceTruncated!==true||turn.assistantText===undefined)||!opt(turn.model,safeLabel)||turn.model!==undefined&&turn.metrics===undefined)return;
  if(turn.metrics!==undefined){const m=turn.metrics;if(!only(m,['read','write','readCache','writeCache','inputTotal','observedModelCalls','averageTps','peakTps','rpm','cacheHitPercent','tokenBasis','providerTools','nativeTools','toolRounds','toolCountsTruncated','elapsedMs'])||turn.assistantText===undefined||!uint(m.observedModelCalls)||!['read','write','readCache','writeCache','inputTotal'].every(k=>opt(m[k],uint))||!['averageTps','peakTps','rpm'].every(k=>opt(m[k],finite))||!opt(m.cacheHitPercent,x=>finite(x)&&x<=100)||!opt(m.tokenBasis,tokenBasis)||!opt(m.providerTools,tools)||!opt(m.nativeTools,tools)||!opt(m.toolRounds,uint)||!opt(m.toolCountsTruncated,x=>typeof x==='boolean')||!opt(m.elapsedMs,uint))return}
  bytes+=encoder.encode(turn.userText).length+encoder.encode((turn.assistantText as string|undefined)??'').length;if(bytes>MAX_HISTORY_TEXT_BYTES)return;
  result.push(turn as unknown as CoordinatorHistoryTurn)
 }
 return {availability:v.availability as Content['availability'],totalTurns:v.totalTurns,turns:result,hasMore:v.hasMore};
}
