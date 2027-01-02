import { DOCUMENT } from '@angular/common';
import { Injectable, computed, inject, signal } from '@angular/core';
import { decodeHostMessage, formatTokens, isWorkspaceFileRef, metadataRevision, taskDisplayTitle, visibleArtifactActions,
 type ArtifactRef, type ArtifactAction, type Command, type CommandEnvelope, type ObservedExecution, type ResearchSnapshot,
 type TodoRow, type Statistics, type EffectiveWork, type Role, type TaskState } from '../../../../src/contracts.js';
import { decodeCoordinatorHistory,decodeTaskHistory,type CoordinatorHistorySnapshot,type TaskHistorySnapshot,type CoordinatorHistoryTurn,type TaskCompletionSnapshot,type HistoryMetrics } from '../../../../src/coordinator-history-presentation.js';
import {decodeCoordinatorSnapshot,type CoordinatorSnapshot} from '../../../../src/coordinator-presentation.js';
import {graphRevisionLabel} from '../../../../src/graph-record-labels.js';
import {RESEARCH_COMPOSER_HOST} from '../research-composer/composer-store';
import {projectApiStatistics} from '../api-statistics/api-statistics-store';
import {projectMessageBlocks,type MessageBlock} from './message-blocks';

type History=TaskHistorySnapshot|CoordinatorHistorySnapshot;
/** Coordinator read-only receipt has a phase, not a scheduler TaskState. */
type ConversationSnapshot=Omit<ResearchSnapshot,'status'>&{status?:TaskState};
const actual=(s:ConversationSnapshot):s is ResearchSnapshot=>s.status!==undefined;
type Scope={epoch:number;projectId:string;taskId:string;revision:number;generation:string|null};
interface ArtifactView {id:string;title:string;action?:ArtifactAction;source:ArtifactRef}
type MessageKind='user'|'coordinator_input'|'assistant'|'api_result'|'report'|'tool'|'complete';
interface CardTime {text:string;datetime?:string;title?:string}
interface MessageView{
  id:string;kind:MessageKind;text:string;variant:'human'|'coordinator'|'api';title?:string;times:CardTime[];statistics:string[];
  timingNote?:string;statisticsNote?:string;showBody?:boolean;
  blocks:MessageBlock[];legacyFile?:string;artifacts:ArtifactView[];truncated?:boolean;
}
const roles:Record<Role,[string,string]>={coordinator:['协调','Coordinator'],executor:['执行','Executor'],verifier:['验证','Verifier'],writer:['写作','Writer'],reviewer:['审查','Reviewer'],researcher:['研究器','Researcher']};
const taskStates:Record<TaskState,[string,string]>={pending:['等待','Pending'],claimed:['已领取','Claimed'],running:['进行中','Running'],completed:['完成','Completed'],failed:['失败','Failed'],cancelled:['取消','Cancelled'],interrupted:['中断','Interrupted'],invalidated:['失效','Invalidated']};
const todoStates:Record<TodoRow['status'],[string,string]>={pending:['等待','Pending'],running:['进行中','Running'],done:['完成','Done'],invalidated:['失效','Invalidated'],failed:['失败','Failed']};
const outcomes:Record<NonNullable<CoordinatorHistoryTurn['outcome']>,[string,string]>={completed:['完成','Completed'],cancelled:['取消','Cancelled'],failed:['失败','Failed'],interrupted:['中断','Interrupted'],cancelled_before_dispatch:['发送前取消','Cancelled before dispatch']};
const choose=(en:boolean,zh:string,english:string)=>en?english:zh;
const key=(s:ConversationSnapshot)=>JSON.stringify([s.projectId,s.taskId,s.progress?.projectGeneration??null]);
const uuid=(s:string)=>s!=='00000000-0000-0000-0000-000000000000'&&/^[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}$/.test(s);
function time(ms:number|undefined,en:boolean):string|undefined{
  return ms===undefined||ms>8640000000000000?undefined:new Intl.DateTimeFormat(en?'en-US':'zh-CN',{hour:'2-digit',minute:'2-digit',second:'2-digit',hour12:false}).format(ms);
}
function duration(ms:number|undefined):string|undefined{
  if(ms===undefined)return;return ms<1000?ms+'ms':ms>=3600000?Math.floor(ms/3600000)+'h '+Math.floor(ms/60000%60)+'m':Math.floor(ms/60000)+'m '+String(Math.floor(ms/1000%60)).padStart(2,'0')+'s';
}
function workText(work:EffectiveWork|undefined,en:boolean):string|undefined{
  const measured=duration(work?.measuredMs);
  return measured===undefined?undefined:measured+(work?.agentTimeUnknown?choose(en,'（Agent 未计）',' (Agent time not measured)'):'');
}
const field=(label:string,value:string|number|undefined)=>value===undefined?undefined:label+' '+value;
const parts=(values:(string|undefined)[])=>values.filter((v):v is string=>v!==undefined);
function todoView(todo:TodoRow,en:boolean){
  return {id:todo.id,title:todo.title,status:todo.status,label:todoStates[todo.status][en?1:0],done:todo.status==='done',reason:todo.reason,
    timing:parts([field(choose(en,'开始','Start'),time(todo.startMs,en)),field(choose(en,'结束','End'),time(todo.endMs,en)),field(choose(en,'失效','Invalidated'),time(todo.invalidatedMs,en)),field(choose(en,'历时','Elapsed'),duration(todo.elapsedMs)),field(choose(en,'工作','Work'),workText(todo.effectiveWork,en)),field(choose(en,'轮次','Turns'),todo.rounds),field(choose(en,'工具','Tools'),todo.toolCalls)]).join('  ·  ')};
}
function recordedStats(m:HistoryMetrics|undefined,en:boolean):string[]{
  if(!m)return [];
  // Provider/native counts have different sources. No fabricated total and
  // no per-call attribution of a complete physical turn's metrics.
  const tools=(label:string,x:HistoryMetrics['providerTools'])=>{
    if(!x)return;
    const extra=parts([x.failed?field(choose(en,'失败','Failed'),x.failed):undefined,
      x.denied?field(choose(en,'拒绝','Denied'),x.denied):undefined,
      x.unresolved?field(choose(en,'未决','Unresolved'),x.unresolved):undefined]);
    return label+' '+x.completed+'/'+x.started+(extra.length?' ('+extra.join(' · ')+')':'');
  };
  return parts([tools(choose(en,'供应商工具','Provider tools'),m.providerTools),tools(choose(en,'Native 工具','Native tools'),m.nativeTools),
    field(choose(en,'工具轮次','Tool turns'),m.toolRounds),
    m.toolCountsTruncated?choose(en,'工具记录不完整','Tool records incomplete'):undefined,
    field(m.inputTotal===undefined?choose(en,'读取','Read'):choose(en,'输入','Input'),m.inputTotal!==undefined?formatTokens(m.inputTotal):m.read!==undefined?formatTokens(m.read):undefined),
    field(choose(en,'输出','Write'),m.write===undefined?undefined:formatTokens(m.write)),
    field(choose(en,'读缓存','Read cache'),m.readCache===undefined?undefined:formatTokens(m.readCache)),field(choose(en,'写缓存','Write cache'),m.writeCache===undefined?undefined:formatTokens(m.writeCache)),
    field('TPS',m.averageTps?.toFixed(2)),field('Max TPS',m.peakTps?.toFixed(2)),field('RPM',m.rpm?.toFixed(2)),
    field(choose(en,'缓存','Cache'),m.cacheHitPercent===undefined?undefined:m.cacheHitPercent.toFixed(2)+'%'),
    m.tokenBasis==='legacy_response_unknown_scope'?choose(en,'旧记录：Token 范围未知','Legacy record: token scope unknown'):undefined,
    field(choose(en,'观测模型调用','Observed model calls'),m.observedModelCalls)]);
}
const statisticsNote=(en:boolean)=>choose(en,'关联的本轮实际记录；工具数为完成/开始，供应商与 Native 分列，不按单次工具归属','Actual associated turn records; tool counts are completed/started, provider and native counted separately, not attributed to one invocation');
const fullTime=(ms:number,en:boolean)=>new Date(ms).toLocaleString(en?'en-US':'zh-CN',{hour12:false});
function cardTime(label:string,ms:number|undefined,en:boolean):CardTime|undefined{
  const shown=time(ms,en);if(ms===undefined||shown===undefined)return;
  return {text:label+' '+shown,datetime:new Date(ms).toISOString(),title:fullTime(ms,en)};
}
const cardStatus=(text:string|undefined):CardTime|undefined=>text===undefined?undefined:{text};
const timeParts=(items:(CardTime|undefined)[])=>items.filter((v):v is CardTime=>v!==undefined);
function turnTimes(t:CoordinatorHistoryTurn,en:boolean):CardTime[]{
  return timeParts([cardTime(choose(en,'轮次开始','Turn start'),t.startedMs,en),cardTime(choose(en,'轮次结束','Turn end'),t.endedMs,en)]);
}
function compactHeader(s:ConversationSnapshot,h:History|null,en:boolean):string{
  const e=s.progress?.execution,st=s.stats,turns=h?.availability==='available'?h.turns:[];
  const sum=(k:'inputTotal'|'write')=>{
    const values=turns.map(t=>t.metrics?.[k]).filter((n):n is number=>n!==undefined);
    const n=values.reduce((a,b)=>a+b,0);return values.length&&Number.isSafeInteger(n)?n:undefined;
  };
  const one=turns.length===1?turns[0]?.metrics:undefined;
  const input=e?e.inputTotal:st?undefined:sum('inputTotal'),output=e?e.write:st?st.write:sum('write');
  const cache=e?e.cacheHitPercent:st?st.cacheHitPercent:one?.cacheHitPercent,rpm=e?e.observedWallRpm:st?st.rpm:one?.rpm;
  let tpm:number|undefined;
  if(!st&&h?.availability==='available'&&!h.hasMore&&turns.length&&(!e||e.startedAttempts===1&&e.linkedPhysicalTurns===turns.length&&e.inputTotal===sum('inputTotal')&&e.write===sum('write'))&&
    turns.every(t=>t.metrics&&['provider_turn','observed_model_calls'].includes(t.metrics.tokenBasis??'')&&Number.isSafeInteger(t.metrics.inputTotal)&&Number.isSafeInteger(t.metrics.write)&&Number.isSafeInteger(t.metrics.elapsedMs)&&t.metrics.elapsedMs!>0)){
    const total=(sum('inputTotal')??NaN)+(sum('write')??NaN),wall=turns.reduce((n,t)=>n+t.metrics!.elapsedMs!,0);
    if(Number.isSafeInteger(total)&&Number.isSafeInteger(wall)&&wall>0)tpm=total*60000/wall;
  }
  const fmt=(n:number|undefined,f:(n:number)=>string=formatTokens)=>n===undefined?'—':f(n);
  return [choose(en,'输入','Input')+':'+fmt(input),choose(en,'输出','Output')+':'+fmt(output),choose(en,'缓存','Cache')+':'+fmt(cache,n=>n.toFixed(2)+'%'),'RPM:'+fmt(rpm),'TPM:'+fmt(tpm),choose(en,'金额','Cost')+':—'].join('  ');
}
function observed(s:ConversationSnapshot,en:boolean,h:History|null){
  const stats=s.stats,e=s.progress?.execution;
  const rows=e?parts([field(e.inputTotal===undefined?'Read':'Input',(e.inputTotal??e.read)===undefined?undefined:formatTokens((e.inputTotal??e.read)!)),field('Write',e.write===undefined?undefined:formatTokens(e.write)),field('Read cache',e.readCache===undefined?undefined:formatTokens(e.readCache)),field('Write cache',e.writeCache===undefined?undefined:formatTokens(e.writeCache)),field('Turns',e.linkedPhysicalTurns),field('Tool rounds',e.toolRounds),field('Tools',e.distinctObservedToolCalls),field('TPS',e.averageWallTps?.toFixed(2)),field('Max TPS',e.peakReportedTps?.toFixed(2)),field('RPM',e.observedWallRpm?.toFixed(2)),field('Cache',e.cacheHitPercent===undefined?undefined:e.cacheHitPercent.toFixed(2)+'%')]):
  stats?parts([field('Read',stats.read===undefined?undefined:formatTokens(stats.read)),field('Write',stats.write===undefined?undefined:formatTokens(stats.write)),field('Read cache',stats.readCache===undefined?undefined:formatTokens(stats.readCache)),field('Write cache',stats.writeCache===undefined?undefined:formatTokens(stats.writeCache)),field('Turns',stats.rounds),field('Tools',stats.toolCalls),field('TPS',stats.currentTps?.toFixed(2)),field('Avg TPS',stats.averageTps?.toFixed(2)),field('Max TPS',stats.peakTps?.toFixed(2)),field('RPM',stats.rpm?.toFixed(2)),field('Cache',stats.cacheHitPercent===undefined?undefined:stats.cacheHitPercent.toFixed(2)+'%')]):[];
  return {rows,compact:compactHeader(s,h,en),coverage:e?choose(en,'归档观测统计，非实时总量','Archived observations, not live totals'):undefined};
}
function artifactView(s:ConversationSnapshot,a:ArtifactRef,connected:boolean):ArtifactView{
 const allowed=connected&&actual(s)?visibleArtifactActions(s,a):[];const preferred=a.kind==='source'?'open':'preview';
 return {id:a.receiptId,title:a.file.relativePath,action:allowed.includes(preferred)?preferred:allowed[0],source:a};
}
function recordedMessages(h:History,en:boolean):MessageView[]{
  const rows:MessageView[]=[];
  const child='taskId' in h,completion=child?h.completion:undefined;
  let completionRendered=false;
  if(h.availability==='available'){
    for(const t of h.turns){
      if(t.userText)rows.push({id:'history-'+t.index+'-human',kind:child?'coordinator_input':'user',text:t.userText,
        variant:child?'coordinator':'human',title:child?choose(en,'任务指令','Task instruction'):undefined,times:[],statistics:[],blocks:projectMessageBlocks(t.userText,false),artifacts:[]});
      if(t.assistantText===undefined)continue;
      // Text equality alone is not a duplicate receipt. Preserve the actual
      // terminal turn position and its metrics only with the exact native
      // duplicate witness validated by decodeTaskHistory.
      if(completion&&completion.duplicateTurnIndex===t.index&&t.assistantText===completion.report&&!t.sourceTruncated){
        rows.push(completionView(completion,en,t));completionRendered=true;continue;
      }
      const unsent=t.outcome==='cancelled_before_dispatch',statistics=recordedStats(t.metrics,en);
      rows.push({id:'history-'+t.index+'-api',kind:'assistant',text:t.assistantText,variant:'api',
        title:unsent?choose(en,'发送前取消','Cancelled before dispatch'):choose(en,'API 回复','API reply'),
        times:[...turnTimes(t,en),...timeParts([!unsent&&t.outcome?cardStatus(outcomes[t.outcome][en?1:0]):undefined])],
        statistics,statisticsNote:statistics.length?statisticsNote(en):undefined,blocks:projectMessageBlocks(t.assistantText,true),
        artifacts:[],truncated:t.sourceTruncated,showBody:!unsent||t.assistantText.length>0});
    }
  }
  // A separately committed complete receipt can survive missing history.
  if(completion&&!completionRendered)rows.push(completionView(completion,en));
  return rows;
}
function completionView(c:TaskCompletionSnapshot,en:boolean,duplicate?:CoordinatorHistoryTurn):MessageView{
 const actual=c.actualTiming,stat=recordedStats(duplicate?.metrics,en);
 const times=actual?timeParts([cardTime(choose(en,'开始','Start'),actual.startedMs,en),cardTime(choose(en,'结束','End'),actual.endedMs,en)]):
  [...(duplicate?turnTimes(duplicate,en):[]),...timeParts([cardTime(choose(en,'记录时间','Recorded'),c.committedMs,en)])];
 if(c.outcome!=='completed')times.push({text:c.outcome==='failed'?choose(en,'失败','Failed'):choose(en,'阻塞','Blocked')});
 if(actual)stat.unshift(field(choose(en,'调用历时','Call duration'),duration(actual.elapsedMs))!);
 return {id:'completion-'+c.journalSequence,kind:'complete',variant:'api',title:choose(en,'完成','Completion'),text:c.report,blocks:projectMessageBlocks(c.report,true),artifacts:[],
   times,timingNote:actual?choose(en,'已观测的原生工具调用区间（含审批和传输）；记录时间 ','Observed native tool invocation interval (including approval and transport); recorded ')+fullTime(c.committedMs,en):undefined,
   statistics:stat,statisticsNote:duplicate?.metrics?statisticsNote(en):undefined};
}
function structuredTaskReference(s:ConversationSnapshot,c:CoordinatorSnapshot|null,title:string,role:Role|undefined):object|undefined{
  if(c?.main){const m=c.main;
    return {version:1,kind:'coordinator',projectId:c.projectId,projectGeneration:c.generation,conversationId:m.conversationId,mainRevision:m.revision,title,role:'coordinator',...(m.summary?{summary:m.summary}:{})};
  }
  const p=s.progress;if(!s.status||p?.selection!=='task'||!uuid(s.projectId)||!uuid(s.taskId)||s.projectId===s.taskId||!metadataRevision(p.projectGeneration)||!metadataRevision(p.taskRevision))return;
  const summary=p.committedSummary;return {version:1,kind:'task',projectId:s.projectId,projectGeneration:p.projectGeneration,taskId:s.taskId,taskRevision:p.taskRevision,title,...(role?{role}:{}),...(summary?.legacyText===false&&[...summary.overview].length<=128?{summary:summary.overview}:{}),status:s.status};
}
const encodeReference=(value:object)=>{const bytes=new TextEncoder().encode(JSON.stringify(value));let binary='';for(const b of bytes)binary+=String.fromCharCode(b);return 'litshop-task-ref:v1:'+btoa(binary).replace(/\+/g,'-').replace(/\//g,'_').replace(/=+$/,'');};
@Injectable()
export class ResearchConversationStore{
  private readonly host=inject(RESEARCH_COMPOSER_HOST,{optional:true});
  private readonly document=inject(DOCUMENT);
  private readonly snapshot=signal<ConversationSnapshot|null>(null);
  private readonly history=signal<History|null>(null);
  private readonly coordinator=signal<CoordinatorSnapshot|null>(null);
  private readonly token=signal<Scope|null>(null);
  private counter=0;private epoch=0;
  private readonly prefix=globalThis.crypto?.randomUUID?.()??Date.now().toString(36);
  private readonly summaryOpen=signal(true);
  private readonly progressOpen=signal(false);
  private readonly activity=signal(false);
  readonly statisticsOpen=signal(false);
  private readonly copyFeedback=signal('');
  readonly view=computed(()=>{
    const s=this.snapshot(),scope=this.token();if(!s||!scope)return null;
    const en=s.locale==='en-US',coordinator=this.coordinator(),main=coordinator?.main,h=this.history();
    const role=main?'coordinator':s.progress?.actualAgent?.role??s.role??s.progress?.assignedRole?.role;
    const title=main?(main.title??main.name):taskDisplayTitle(s.taskTitle,s.progress?.permanentTitle);
    const overview=main?.summary??s.progress?.committedSummary?.overview??s.summary?.overview;
    const summary=overview&&[...overview].length>128?[...overview].slice(0,127).join('')+'…':overview;
    const todos=main?.todos??s.todos,counts=main?.todoCounts??s.progress?.todoCounts??{done:todos.filter(t=>t.status==='done').length,total:todos.filter(t=>t.status!=='invalidated').length};
    const complete=counts.total>0&&counts.done===counts.total;
    const current=todos.find(t=>t.status==='running')??todos.find(t=>t.status==='pending')??todos.filter(t=>t.status==='done').at(-1);
    const messages:MessageView[]=s.messages.map(m=>{
      const variant=m.kind==='user'?'human':m.kind==='coordinator_input'?'coordinator':'api';
      return {id:'live-'+m.id,kind:m.kind,text:m.text,variant,title:m.kind==='tool'?choose(en,'工具调用','Tool call'):m.kind==='report'?choose(en,'报告','Report'):variant==='api'?choose(en,'API 回复','API reply'):undefined,
        times:[],statistics:[],blocks:projectMessageBlocks(m.text,variant==='api'),artifacts:(m.artifacts??[]).map(a=>artifactView(s,a,!!this.host)),
        legacyFile:m.file&&isWorkspaceFileRef(m.file)&&!m.artifacts?.some(a=>a.file.relativePath===m.file?.relativePath&&a.file.workspaceId===m.file?.workspaceId&&a.file.generation===m.file?.generation)?m.file.relativePath:undefined};
    });
    // Native history is an alternate exact projection, not another copy
    // of the owner's live transcript. Never repeat physical turns.
    if(messages.length===0&&h){messages.push(...recordedMessages(h,en));}
    else if(h&&'completion' in h&&h.completion){
      // Live rows are a different projection without native turn witness
      // identities. Equal report text cannot suppress a committed receipt.
      // Preserve the live transcript and exactly one actual complete card.
      messages.push(completionView(h.completion,en));
    }
    const usage=observed(s,en,h);
    const apiStatistics=projectApiStatistics(s,h,coordinator,en?'en-US':'zh-CN');
    const ref=structuredTaskReference(s,coordinator,title,role);
    return {scope,en,header:{title,authored:title!==s.taskTitle?s.taskTitle:undefined,icon:role?'agent-'+role:undefined,role:role?roles[role][en?1:0]:undefined,
        status:s.status?taskStates[s.status][en?1:0]:undefined,summary,fullSummary:overview,expanded:this.summaryOpen(),graph:graphRevisionLabel(s.progress?.graphPin,s.progress?.actualAgent?.graphRevision,s.progress?.projectGeneration??''),
        reference:ref,canCopy:!!ref&&!!this.document.defaultView?.navigator.clipboard,feedback:this.copyFeedback(),usage},
      todo:{visible:counts.total>0||todos.length>0,count:counts.done+'/'+counts.total,current:complete?choose(en,'进度全部完成','All steps completed'):current?.title??'',complete,open:this.progressOpen(),
        ratio:counts.total>0?Math.min(100,counts.done/counts.total*100):0,items:todos.map(t=>todoView(t,en)),
        hasMore:!!s.progress?.hasMoreTodos,work:workText(s.progress?.effectiveWork,en)},
      messages,historyUnavailable:h?.availability==='missing'?choose(en,'记录缺失','History missing'):h?.availability==='unavailable'?choose(en,'记录不可用','History unavailable'):undefined,hasMoreHistory:!!h?.hasMore,
      activity:this.activity(),canActivity:!!s.progress,tasks:(s.progress?.tasks??[]).map(t=>({id:t.id,title:taskDisplayTitle(t.title,t.permanentTitle),status:taskStates[t.status][en?1:0],state:t.status,work:workText(t.effectiveWork,en),canSelect:!!s.progress?.canSelectTask&&!!this.host})),
      attempts:(s.progress?.attempts??[]).map((attempt,i)=>({id:attempt.id,title:attempt.actualAgent?.name??choose(en,'执行记录 ','Attempt ')+(i+1),state:attempt.status,status:taskStates[attempt.status][en?1:0],
        work:workText(attempt.effectiveWork,en),timing:parts([field(choose(en,'开始','Start'),time(attempt.times.startedMs,en)),field(choose(en,'结束','End'),time(attempt.times.endedMs,en)),field(choose(en,'轮次','Turns'),attempt.execution?.linkedPhysicalTurns),field(choose(en,'工具','Tools'),attempt.execution?.distinctObservedToolCalls)]).join('  ·  ')})),
      artifacts:(s.artifacts??[]).map(a=>artifactView(s,a,!!this.host)),
      apiStatistics,
    };
  });
  private exact(expected:Scope):ConversationSnapshot|null{
    const s=this.snapshot(),t=this.token();return s&&t&&t.epoch===expected.epoch&&t.projectId===expected.projectId&&t.taskId===expected.taskId&&t.generation===expected.generation&&t.revision===expected.revision?s:null;
  }
  setSnapshot(value:ResearchSnapshot|null):boolean{
    if(value===null){this.snapshot.set(null);this.token.set(null);this.history.set(null);this.coordinator.set(null);this.epoch++;return true;}
    const decoded=decodeHostMessage({version:1,type:'research.snapshot',snapshot:value});if(!decoded||decoded.type!=='research.snapshot')return false;
    const s=decoded.snapshot,old=this.snapshot(),same=old&&key(old)===key(s),oldGen=old?.progress?.projectGeneration,newGen=s.progress?.projectGeneration;
    if(old&&old.projectId===s.projectId&&oldGen&&(!newGen||BigInt(newGen)<BigInt(oldGen)))return false;
    if(same&&old&&s.revision<=old.revision)return false;
    if(!same){this.epoch++;this.summaryOpen.set(true);this.progressOpen.set(false);this.activity.set(false);this.statisticsOpen.set(false);this.copyFeedback.set('');}
    this.history.set(null);this.coordinator.set(null);this.token.set({epoch:this.epoch,projectId:s.projectId,taskId:s.taskId,revision:s.revision,generation:newGen??null});this.snapshot.set(s);return true;
  }
  /** The native owner may publish only the coordinator projection after a
   * selection. It does not supply a scheduler status or send permissions. */
  setCoordinatorOnly(raw:unknown):boolean{
    const c=decodeCoordinatorSnapshot(raw);if(!c?.main)return false;
    const m=c.main,old=this.token(),prior=this.snapshot();
    const same=!!old&&!!prior&&!actual(prior)&&old.projectId===c.projectId&&old.taskId===m.conversationId&&old.generation===c.generation;
    if(same&&old&&c.viewRevision<old.revision)return false;
    if(same&&old&&c.viewRevision===old.revision&&this.coordinator()?.main?.revision===m.revision)return true;
    if(!same){this.epoch++;this.summaryOpen.set(true);this.progressOpen.set(false);this.activity.set(false);this.statisticsOpen.set(false);this.copyFeedback.set('');}
    this.history.set(null);this.coordinator.set(c);this.token.set({epoch:this.epoch,projectId:c.projectId,taskId:m.conversationId,revision:c.viewRevision,generation:c.generation});
    this.snapshot.set({projectId:c.projectId,taskId:m.conversationId,revision:c.viewRevision,taskTitle:m.name,locale:this.document.documentElement.lang==='en-US'?'en-US':'zh-CN',todos:m.todos,messages:[],canSend:false,canStop:false,canAttach:false,queueModes:[],queue:[],attachments:[]});
    return true;
  }
  setCoordinator(raw:unknown):boolean{
    if(raw===null||raw===undefined){this.coordinator.set(null);return true;}
    const c=decodeCoordinatorSnapshot(raw),s=this.snapshot();
    if(!c?.main||!s||s.progress?.selection!=='project'||c.projectId!==s.projectId||c.generation!==s.progress.projectGeneration||c.viewRevision!==s.revision
      ||(s.taskId!==s.projectId&&c.main.conversationId!==s.taskId))return false;
    this.coordinator.set(c);return true;
  }
  setHistory(raw:unknown):boolean{
    if(raw===null||raw===undefined){this.history.set(null);return true;}
    const s=this.snapshot(),p=s?.progress;if(!s)return false;
    if(p?.selection==='task'&&p.projectGeneration){
      const h=decodeTaskHistory(raw);
      if(!h||h.projectId!==s.projectId||h.taskId!==s.taskId||h.generation!==p.projectGeneration||h.viewRevision!==s.revision||h.attemptId!==p.lastAttemptId||!p.attempts?.some(a=>a.id===h.attemptId))return false;
      this.history.set(h);return true;
    }
    const h=decodeCoordinatorHistory(raw),c=this.coordinator();
    if(!h||!c?.main||h.projectId!==c.projectId||h.generation!==c.generation||h.viewRevision!==c.viewRevision||h.conversationId!==c.main.conversationId||h.mainRevision!==c.main.revision)return false;
    this.history.set(h);return true;
  }
  toggleSummary(scope:Scope){if(this.exact(scope))this.summaryOpen.update(x=>!x);}
  toggleProgress(scope:Scope){if(this.exact(scope))this.progressOpen.update(x=>!x);}
  selectActivity(scope:Scope,active:boolean){if(this.exact(scope)){this.activity.set(active);this.progressOpen.set(false);}}
  openStatistics(scope:Scope){if(this.exact(scope))this.statisticsOpen.set(true);}
  async copy(scope:Scope):Promise<void>{
    if(!this.exact(scope))return;
    const ref=this.view()?.header.reference,clipboard=this.document.defaultView?.navigator.clipboard;if(!ref||!clipboard)return;
    const locale=this.view()?.en===true;
    try{
      const text=encodeReference(ref),mime='application/vnd.litshop.task-ref+json',webMime='web '+mime;
      let copied=false;
      if(typeof ClipboardItem!=='undefined'&&typeof ClipboardItem.supports==='function'&&ClipboardItem.supports(webMime)&&typeof clipboard.write==='function'){
        try{await clipboard.write([new ClipboardItem({'text/plain':new Blob([text],{type:'text/plain'}),[webMime]:new Blob([JSON.stringify(ref)],{type:mime})})]);copied=true;}catch{/* portable structured text remains available */}
      }
      if(!copied)await clipboard.writeText(text);
      if(this.exact(scope))this.copyFeedback.set(choose(locale,'已复制任务引用','Task reference copied'));
    }
    catch{if(this.exact(scope))this.copyFeedback.set(choose(locale,'复制失败','Copy failed'));}
  }
  dispatch(scope:Scope,command:Command):boolean{
    const s=this.exact(scope),host=this.host;if(!s||!host||!actual(s))return false;
    let admitted=false;
    if(command.kind==='select_task')admitted=s.progress?.canSelectTask===true&&!!s.progress.tasks?.some(t=>t.id===command.taskId);
    else if(command.kind==='open_artifact'){
      const matches=[...(s.artifacts??[]),...s.messages.flatMap(m=>m.artifacts??[])].find(a=>JSON.stringify(a)===JSON.stringify(command.artifact));
      admitted=!!matches&&visibleArtifactActions(s,matches).includes(command.mode);
    }
    if(!admitted)return false;
    const envelope:CommandEnvelope={version:1,type:'research.intent',projectId:s.projectId,taskId:s.taskId,expectedRevision:s.revision,requestId:'conversation-'+this.prefix+'-'+(++this.counter),command};
    try{return host.send(envelope)!==false;}catch{return false;}
  }
  openArtifact(scope:Scope,item:ArtifactView){if(item.action)this.dispatch(scope,{kind:'open_artifact',artifact:item.source,mode:item.action});}
}
