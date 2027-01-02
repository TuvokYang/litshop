/** Shared, pure API statistics projections; no DOM, clock reads, RPC or
 * synthetic historical points. Moved from the verified legacy renderers so
 * Angular and the old asset consumers use exactly the same algorithms. */
import type {CoordinatorHistoryTurn, HistoryMetrics, CoordinatorHistorySnapshot, TaskHistorySnapshot} from './coordinator-history-presentation.js';
import {formatTokens,formatBalance,type ResearchSnapshot,type ObservedExecution} from './contracts.js';
export type Range = 'hour' | 'day';
export type Series = 'input'|'output'|'total'|'readCache'|'writeCache'|'hit'|'tpm'|'rpm';
type Values = Partial<Record<Series,number>>;
export interface ApiHistoryBin {start:number;end:number;turns:number;values:Values}
export const series:{[K in Series]:[string,string]}={
  total:['Token 总数','Total tokens'],input:['输入','Input'],output:['输出','Output'],readCache:['缓存读取','Cache read'],
  writeCache:['缓存写入','Cache write'],hit:['缓存命中率','Cache hit'],tpm:['TPM','TPM'],rpm:['RPM','RPM']
};
export const tokens:Series[]=['input','output','readCache','writeCache','hit','total'],rates:Series[]=['tpm','rpm'];
export const finite=(n:unknown):n is number=>typeof n==='number'&&Number.isFinite(n)&&n>=0;
const count=(n:unknown):n is number=>finite(n)&&Number.isSafeInteger(n);
type Metrics=HistoryMetrics & {tokenBasis?:string;elapsedMs?:number};
function metrics(turn:CoordinatorHistoryTurn):Metrics|undefined{return turn.metrics}
function validTokens(m:Metrics|undefined){return m&&m.tokenBasis!=='unreported'&&m.tokenBasis!=='legacy_response_unknown_scope'}
function total(rows:readonly CoordinatorHistoryTurn[],get:(t:CoordinatorHistoryTurn)=>number|undefined){
  let sum=0;for(const row of rows){const v=get(row);if(!count(v)||!count(sum+v))return undefined;sum+=v}return sum;
}
function values(rows:readonly CoordinatorHistoryTurn[]):Values{
  if(!rows.length)return {};
  const sum=(k:'inputTotal'|'write'|'readCache'|'writeCache')=>total(rows,r=>{const m=metrics(r);return validTokens(m)?m?.[k]:undefined});
  const input=sum('inputTotal'),output=sum('write'),cache=sum('readCache'),writes=sum('writeCache');
  const v:Values={input,output,readCache:cache,writeCache:writes};
  // Ratios aggregate denominators rather than averaging percentages.
  if(input!==undefined&&input>0&&cache!==undefined&&cache<=input)v.hit=100*cache/input;
  else if(rows.length===1){const m=metrics(rows[0]!);if(validTokens(m)&&finite(m?.cacheHitPercent)&&m.cacheHitPercent<=100)v.hit=m.cacheHitPercent}
  // These are observed rates during turns, not bucket totals divided by an
  // arbitrary 5 minutes/2 hours of idle time, nor account rate limits.
  const wall=total(rows,r=>{const m=metrics(r);const dt=m?.elapsedMs??((r.endedMs??NaN)-r.startedMs);return dt>0?dt:undefined});
  if(wall&&input!==undefined&&output!==undefined&&count(input+output)&&rows.every(r=>['provider_turn','observed_model_calls'].includes(metrics(r)?.tokenBasis??'')))
    v.tpm=(input+output)*60000/wall;
  if(input!==undefined&&output!==undefined&&count(input+output))v.total=input+output;
  // Only count reported model calls where the provider adapter observed the
  // denominator. Unobserved calls (0 with no RPM) are not zero traffic.
  if(rows.every(r=>{const m=metrics(r);return m&&count(m.observedModelCalls)&&m.observedModelCalls>0&&finite(m.rpm)&&m.rpm>0})){
    const calls=total(rows,r=>metrics(r)?.observedModelCalls);
    const minutes=rows.reduce((n,r)=>n+metrics(r)!.observedModelCalls/metrics(r)!.rpm!,0);
    if(calls!==undefined&&minutes>0&&Number.isFinite(minutes))v.rpm=calls/minutes;
  }
  return v;
}
/** Window anchored to last observed completion (not the clock at reload).
 * 24 hourly or 30 daily nonoverlapping buckets; incomplete history remains labelled.
 * No turns, or an unreported component within a bucket, yields a gap. */
export function binApiHistory(turns:readonly CoordinatorHistoryTurn[],range:Range):ApiHistoryBin[]{
  const ended=turns.filter(t=>count(t.endedMs)&&t.endedMs>0&&t.endedMs<=8640000000000000&&t.endedMs>=t.startedMs);
  if(!ended.length)return [];
  const step=range==='day'?86400000:3600000,periods=range==='day'?30:24;
  const latest=ended.reduce((n,t)=>Math.max(n,t.endedMs!),0);
  const start=(Math.floor(latest/step)-periods+1)*step;
  const groups:CoordinatorHistoryTurn[][]=Array.from({length:periods},()=>[]);
  for(const t of ended){const i=Math.floor((t.endedMs!-start)/step);if(i>=0&&i<periods)groups[i]!.push(t)}
  return groups.map((rs,i)=>({start:start+i*step,end:start+(i+1)*step,turns:rs.length,values:values(rs)}));
}

const fullTime=(ms:number)=>new Date(ms).toLocaleString('zh-CN',{hour12:false});
const duration=(ms?:number)=>ms===undefined?'—':ms>=3_600_000?Math.floor(ms/3_600_000)+'h '+Math.floor(ms/60_000%60)+'m':Math.floor(ms/60_000)+'m '+Math.floor(ms/1000%60).toString().padStart(2,'0')+'s';
export function observedUsageLabels(execution:ObservedExecution|undefined){
 if(!execution)return {values:[] as string[],coverage:undefined};
 const x=execution,values=[x.inputTotal===undefined?(x.read===undefined?undefined:'读取 '+formatTokens(x.read)):'输入 '+formatTokens(x.inputTotal),x.write===undefined?undefined:'输出 '+formatTokens(x.write),x.cacheHitPercent===undefined?undefined:'缓存 '+x.cacheHitPercent.toFixed(2)+'%',x.observedWallRpm===undefined?undefined:'RPM '+formatTokens(x.observedWallRpm),x.averageWallTps===undefined?undefined:'TPS '+formatTokens(x.averageWallTps)].filter((v):v is string=>v!==undefined);
 return {values,coverage:'实际累计观测：关联物理轮 '+x.linkedPhysicalTurns+' / 归档开始 '+x.archivedPhysicalStarts+'，尝试 '+x.recordedAttempts+' / '+x.startedAttempts+'；未报告数据不计入'};
}
type HeaderMetric={label:string;value:string};
export function taskHeaderMetrics(s:Pick<ResearchSnapshot,'stats'|'progress'>,history?:CoordinatorHistorySnapshot|TaskHistorySnapshot){
 const metrics:HeaderMetric[]=[],usage:string[]=[];let coverage:string|undefined;
 const elapsed=(n:number)=>n<1000?n+'ms':duration(n);
 const add=(label:string,value:number|undefined,format:(n:number)=>string=String,compact=false)=>{if(value!==undefined){const v=format(value);metrics.push({label,value:v});if(compact)usage.push(label+' '+v)}};
 const p=s.progress,execution=p?.execution,stats=s.stats;
 if(execution){
  const u=observedUsageLabels(execution);usage.push(...u.values);coverage=u.coverage;
  add(execution.inputTotal===undefined?'读取':'输入',execution.inputTotal??execution.read,formatTokens);add('输出',execution.write,formatTokens);add('读缓存',execution.readCache,formatTokens);add('写缓存',execution.writeCache,formatTokens);add('缓存命中率',execution.cacheHitPercent,n=>n.toFixed(2)+'%');add('RPM',execution.observedWallRpm,formatTokens);add('平均 TPS',execution.averageWallTps,formatTokens);add('最高 TPS',execution.peakReportedTps,formatTokens);
  add('轮次',execution.linkedPhysicalTurns);add('模型调用（观测）',execution.observedModelCalls);add('工具轮次（观测）',execution.toolRounds);add('工具调用（观测）',execution.distinctObservedToolCalls);add('已链接历时',execution.linkedWallMs,elapsed);
 }else if(stats){
  add('读取',stats.read,formatTokens,true);add('输出',stats.write,formatTokens,true);add('读缓存',stats.readCache,formatTokens);add('写缓存',stats.writeCache,formatTokens);add('缓存',stats.cacheHitPercent,n=>n.toFixed(2)+'%',true);add('RPM',stats.rpm,formatTokens,true);add('平均 TPS',stats.averageTps,formatTokens);add('最高 TPS',stats.peakTps,formatTokens);add('工具轮次',stats.rounds);add('工具调用',stats.toolCalls);
  if(stats.balance){const v=formatBalance(stats.balance.amount,stats.balance.currency);if(v!==undefined){metrics.push({label:'余额',value:v});usage.push(v)}}
 }else if(history?.availability==='available'&&history.turns.length){
  const turns=history.turns;
  const sum=(get:(turn:typeof turns[number])=>number|undefined)=>{const x=turns.map(get).filter((v):v is number=>v!==undefined);if(!x.length)return undefined;const n=x.reduce((a,b)=>a+b,0);return Number.isSafeInteger(n)?n:undefined};
  coverage='实际已加载 '+turns.length+' / '+history.totalTurns+' 记录轮次；仅合计已报告的数值，缺失未计入';
  // Input total and raw read have different semantics. Never merge them.
  add('输入',sum(t=>t.metrics?.inputTotal),formatTokens,true);add('读取',sum(t=>t.metrics?.read),formatTokens,false);add('输出',sum(t=>t.metrics?.write),formatTokens,true);add('读缓存',sum(t=>t.metrics?.readCache),formatTokens);add('写缓存',sum(t=>t.metrics?.writeCache),formatTokens);add('模型调用（观测）',sum(t=>t.metrics?.observedModelCalls));
  add('轮次',turns.length,String,usage.length===0);add('已读结束轮次历时',sum(t=>t.endedMs===undefined?undefined:t.endedMs-t.startedMs),elapsed);
 }
 add('开始',p?.times?.startedMs,fullTime);add('结束',p?.times?.endedMs,fullTime);add('失效',p?.times?.invalidatedMs,fullTime);
 if(p?.effectiveWork?.measuredMs!==undefined)add('工作',p.effectiveWork.measuredMs,n=>elapsed(n)+(p.effectiveWork?.coverage==='partial'?'（部分）':''));
 const first=metrics[0];if(!usage.length&&first)usage.push(first.label+' '+first.value);
 return {metrics,usage,coverage};
}
/** The compact header stays structurally stable even when a read-only
 * receipt did not report provider metrics. Unknown is never zero. Raw read
 * tokens are not promoted to inputTotal; no TPS→TPM or cost inference. */
export function compactHeaderUsage(s:Pick<ResearchSnapshot,'stats'|'progress'>,history?:CoordinatorHistorySnapshot|TaskHistorySnapshot):string[]{
 const e=s.progress?.execution,st=s.stats,turns=history?.availability==='available'?history.turns:[];
 const sum=(key:'inputTotal'|'write')=>{const values=turns.map(t=>t.metrics?.[key]).filter((n):n is number=>n!==undefined);if(!values.length)return undefined;const n=values.reduce((a,b)=>a+b,0);return Number.isSafeInteger(n)?n:undefined};
 const one=turns.length===1?turns[0]?.metrics:undefined;
 const input=e?e.inputTotal:st?undefined:sum('inputTotal'),output=e?e.write:st?st.write:sum('write'),cache=e?e.cacheHitPercent:st?st.cacheHitPercent:one?.cacheHitPercent,rpm=e?e.observedWallRpm:st?st.rpm:one?.rpm;
 const v=(n:number|undefined,format:(n:number)=>string=formatTokens)=>n===undefined?'—':format(n);
 // TPM only from complete comparable per-turn reported token+elapsed
 // receipts; no TPS conversion and no averaging rates across missing data.
 let tpm:number|undefined;
 if(!st&&history?.availability==='available'&&!history.hasMore&&turns.length&&(!e||e.startedAttempts===1&&e.linkedPhysicalTurns===turns.length&&e.inputTotal===sum('inputTotal')&&e.write===sum('write'))&&turns.every(t=>t.metrics&&['provider_turn','observed_model_calls'].includes(t.metrics.tokenBasis??'')&&Number.isSafeInteger(t.metrics.inputTotal)&&Number.isSafeInteger(t.metrics.write)&&Number.isSafeInteger(t.metrics.elapsedMs)&&t.metrics.elapsedMs!>0)){
   const total=(sum('inputTotal')??NaN)+(sum('write')??NaN),wall=turns.reduce((n,t)=>n+t.metrics!.elapsedMs!,0);
   if(Number.isSafeInteger(total)&&Number.isSafeInteger(wall)&&wall>0)tpm=total*60000/wall;
 }
 // Keep the sixth slot from the approved header. Account balance is
 // separate from billed task cost, which the current RPC does not report.
 return ['输入:'+v(input),'输出:'+v(output),'缓存:'+v(cache,n=>n.toFixed(2)+'%'),'RPM:'+v(rpm),'TPM:'+v(tpm),'金额:—'];

}
