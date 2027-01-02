import {bindComposerPopup} from './composer-popup.js';
import {createEvidenceDialog,type EvidenceLoader} from './research-evidence-dialog.js';
import {graphRevisionLabel} from './research-graph-records.js';
import {renderRichContent} from './rich-content.js';
import {anchorApiStatistics,createApiStatisticsPanel} from './api-statistics.js';
import {decodeHostMessage,taskDisplayTitle,formatTokens,formatBalance,progressLabels,isWorkspaceFileRef,visibleArtifactActions,type ArtifactRef,type Command,type CommandEnvelope,type ResearchHost,type ResearchSnapshot,type ChoiceGroup,type TodoRow,type Statistics,type Role,type TaskState,type ProgressCounts,type ProgressTimes,type EffectiveWork,type RecordedTurn,type ActualAgent,type ProgressTaskRow,type ToolCounts,type ObservedExecution} from './contracts.js';
import {decodeCoordinatorHistory,decodeTaskHistory,type CoordinatorHistorySnapshot,type TaskHistorySnapshot,type HistoryMetrics,type CoordinatorHistoryTurn,type TaskCompletionSnapshot} from './coordinator-history-presentation.js';
import {decodeCoordinatorSnapshot,type CoordinatorSnapshot} from './coordinator-presentation.js';
import {ArtifactTabPanel,validateArtifactDocument} from './artifact-tab-panel.js';
import {TaskCardHover,type TaskCardDetailLoader} from './task-card-hover.js';
import {decodeHandoffHistory,decodeHandoffDetail,counterpart,type HandoffHistory,type HandoffRow,type HandoffDetail,type HandoffDetailQuery,type HandoffNavigation} from './handoff-presentation.js';
import {renderHandoffCard} from './handoff-card.js';
import {nativeComposerOperation,isNewTaskCommand,isReservedNewTaskCommand,type NativeResearchView,type NativeResearchOperation} from './native-research-contract.js';
import {NativeTaskController,decodeNativeTaskSelection,type NativeTaskPort,type NativeTaskSelection} from './native-task-port.js';
const el=<K extends keyof HTMLElementTagNameMap>(tag:K,cls='',text?:string):HTMLElementTagNameMap[K]=>{
  const n=document.createElement(tag);if(cls)n.className=cls;if(text!==undefined)n.textContent=text;return n;
};
const button=(text:string,cls='ghost',action?:()=>void)=>{const b=el('button',cls,text);b.type='button';if(action)b.onclick=action;return b};
const roleNames:Record<Role,string>={coordinator:'协调',executor:'执行',verifier:'验证',writer:'写作',reviewer:'审查',researcher:'研究器'};
const operations={read:'读取',edit:'编辑',delete:'删除',execute:'执行',external:'外部连接',network:'联网'} as const;
const modeLabels={manual:'手动',scoped_auto:'自动授权',reviewer:'审查'} as const;
const stateLabels={pending:'等待',running:'进行中',done:'完成',invalidated:'失效',failed:'失败'} as const;
const taskStates:Record<TaskState,string>={pending:'等待',claimed:'已领取',running:'进行中',completed:'完成',failed:'失败',cancelled:'取消',interrupted:'中断',invalidated:'失效'};
const fullTime=(ms:number)=>new Date(ms).toLocaleString('zh-CN',{hour12:false});
const time=(ms?:number)=>ms===undefined||ms>8.64e15?'—':new Intl.DateTimeFormat('zh-CN',{hour:'2-digit',minute:'2-digit',second:'2-digit',hour12:false}).format(ms);
const duration=(ms?:number)=>ms===undefined?'—':ms>=3_600_000?Math.floor(ms/3_600_000)+'h '+Math.floor(ms/60_000%60)+'m':Math.floor(ms/60_000)+'m '+Math.floor(ms/1000%60).toString().padStart(2,'0')+'s';
const formatDecimal=(v:number)=>v.toFixed(2);
// Only an actual loaded checklist contributes to the current item; a host's
// exact count may cover paged-out rows and therefore takes precedence.
type TodoChromeSnapshot=Pick<ResearchSnapshot,'progress'|'locale'>&{todos:readonly Omit<TodoRow,'id'>[]};
export function deriveTodoDisclosure(s:TodoChromeSnapshot,exactCounts?:ProgressCounts){
  const counts=exactCounts??s.progress?.todoCounts??{done:s.todos.filter(t=>t.status==='done').length,total:s.todos.filter(t=>t.status!=='invalidated').length};
  const complete=counts.total>0&&counts.done===counts.total;
  const current=s.todos.find(t=>t.status==='running')??s.todos.find(t=>t.status==='pending')??s.todos.filter(t=>t.status==='done').at(-1);
  return {counts,complete,visible:counts.total>0||s.todos.length>0,currentTitle:complete?'进度全部完成':current?.title,showEdge:counts.total>0&&counts.done!==counts.total};
}
export function messagePresentation(kind:ResearchSnapshot['messages'][number]['kind']){
  return kind==='user'?'message human':kind==='coordinator_input'?'message agent task-instruction':'message api-result';
}
type ApiCardKind='assistant'|'api_result'|'tool'|'report'|'complete';
const apiTitles:Record<ApiCardKind,string>={assistant:'API 回复',api_result:'API 回复',tool:'工具调用',report:'报告',complete:'完成'};
const turnOutcomes={completed:'完成',cancelled:'取消',failed:'失败',interrupted:'中断',cancelled_before_dispatch:'发送前取消'} as const;
/** Rich renderer seam: only the body gets Markdown/typed rich content.
 * Never feed a card title, metrics, or duplicate summary through the body. */
export function renderConversationBody(target:HTMLElement,text:string):void{renderRichContent(target,text)}
export function recordedCardStatistics(m?:HistoryMetrics):string[]{
  if(!m)return [];
  const result:string[]=[];
  // Source-specific counts are not additive. Each group is the whole
  // recorded physical turn, NOT the timing or cost of a single tool call.
  const tool=(label:string,t?:ToolCounts)=>{if(!t)return;const extra=[t.failed?'失败 '+t.failed:undefined,t.denied?'拒绝 '+t.denied:undefined,t.unresolved?'未决 '+t.unresolved:undefined].filter(Boolean);result.push(label+' '+t.completed+'/'+t.started+(extra.length?' ('+extra.join(' · ')+')':''))};
  tool('供应商工具',m.providerTools);tool('Native 工具',m.nativeTools);
  if(m.toolRounds!==undefined)result.push('工具轮次 '+m.toolRounds);
  if(m.toolCountsTruncated)result.push('工具记录不完整');
  if(m.inputTotal!==undefined)result.push('输入 '+formatTokens(m.inputTotal));else if(m.read!==undefined)result.push('读取 '+formatTokens(m.read));
  if(m.write!==undefined)result.push('输出 '+formatTokens(m.write));
  if(m.readCache!==undefined)result.push('读缓存 '+formatTokens(m.readCache));
  if(m.writeCache!==undefined)result.push('写缓存 '+formatTokens(m.writeCache));
  if(m.cacheHitPercent!==undefined)result.push('缓存 '+m.cacheHitPercent.toFixed(2)+'%');
  if(m.tokenBasis==='legacy_response_unknown_scope')result.push('旧记录：Token 范围未知');
  if(m.observedModelCalls!==undefined)result.push('观测模型调用 '+m.observedModelCalls);
  return result;
}
/** The archive wire contains an owner-visible reply plus per-physical-turn
 * receipts. It does not contain per-tool individual calls or timestamps;
 * title and statistics must not claim that a reply is a tool invocation. */
export function renderApiCard(kind:ApiCardKind,text:string,turn?:Pick<CoordinatorHistoryTurn,'startedMs'|'endedMs'|'outcome'|'metrics'|'sourceTruncated'>,completion?:TaskCompletionSnapshot){
  const card=el('article','message api-result api-call-card');card.dataset.kind=kind;
  const header=el('div','api-card-header'),heading=el('div','api-card-heading');
  const unsent=turn?.outcome==='cancelled_before_dispatch';
  const title=el('span','api-card-title',unsent?'发送前取消':apiTitles[kind]);heading.append(title);
  if(turn||completion){
    const times=el('div','api-card-times');
    const item=(label:string,ms:number)=>{const t=el('time','api-card-time',label+' '+time(ms));t.title=fullTime(ms);t.setAttribute('datetime',new Date(ms).toISOString());return t};
    if(completion?.actualTiming){times.append(item('开始',completion.actualTiming.startedMs),item('结束',completion.actualTiming.endedMs));times.title='已观测的原生工具调用区间（含审批和传输）；记录时间 '+fullTime(completion.committedMs)}
    else if(turn){times.append(item('轮次开始',turn.startedMs));if(turn.endedMs!==undefined)times.append(item('轮次结束',turn.endedMs));if(turn.outcome&&!completion&&!unsent)times.append(el('span','api-card-outcome',turnOutcomes[turn.outcome]))}
    if(completion){if(!completion.actualTiming)times.append(item('记录时间',completion.committedMs));if(completion.outcome!=='completed')times.append(el('span','api-card-outcome',completion.outcome==='blocked'?'阻塞':'失败'))}
    heading.append(times);
  }
  header.append(heading);
  const stats=recordedCardStatistics(turn?.metrics);
  if(completion?.actualTiming)stats.unshift('调用历时 '+(completion.actualTiming.elapsedMs<1000?completion.actualTiming.elapsedMs+'ms':duration(completion.actualTiming.elapsedMs)));
  if(stats.length){const row=el('div','api-card-statistics',stats.join('  ·  '));row.title='关联的本轮实际记录；工具数为完成/开始，供应商与 Native 分列，不按单次工具归属';header.append(row)}
  if(turn?.sourceTruncated)card.setAttribute('aria-description','原记录已截断');
  const body=el('div','message-body api-card-content');renderConversationBody(body,text);
  // Checklist and dependency receipts are already available in the task progress and board.
  // Render only the report body here: no repeated progress or raw internal UUIDs.
  card.append(header);if(!unsent||text.length)card.append(body);return {card,body};
}

export function observedUsageLabels(execution:ObservedExecution|undefined){
 if(!execution)return {values:[] as string[],coverage:undefined};
 const x=execution,values=[x.inputTotal===undefined?(x.read===undefined?undefined:'读取 '+formatTokens(x.read)):'输入 '+formatTokens(x.inputTotal),x.write===undefined?undefined:'输出 '+formatTokens(x.write),x.cacheHitPercent===undefined?undefined:'缓存 '+x.cacheHitPercent.toFixed(2)+'%',x.observedWallRpm===undefined?undefined:'RPM '+formatTokens(x.observedWallRpm),x.averageWallTps===undefined?undefined:'TPS '+formatTokens(x.averageWallTps)].filter((v):v is string=>v!==undefined);
 return {values,coverage:'实际累计观测：关联物理轮 '+x.linkedPhysicalTurns+' / 归档开始 '+x.archivedPhysicalStarts+'，尝试 '+x.recordedAttempts+' / '+x.startedAttempts+'；未报告数据不计入'};
}
/** Portable display-only references. A clipboard value is untrusted and is
 * never an execution/selection grant. Only exact durable projected scope is
 * copied; no prompt content, local paths, or credentials. */
export type TaskReference={version:1;kind:'task';projectId:string;projectGeneration:string;taskId:string;taskRevision:string;title:string;role?:Role;summary?:string;status:TaskState}|{version:1;kind:'coordinator';projectId:string;projectGeneration:string;conversationId:string;mainRevision:string;title:string;role:'coordinator';summary?:string};
type HeaderSnapshot=Pick<ResearchSnapshot,'projectId'|'taskId'|'taskTitle'|'role'|'stats'|'progress'|'summary'|'todos'|'status'>;
type HeaderChromeSnapshot=TodoChromeSnapshot&Pick<HeaderSnapshot,'taskTitle'|'role'|'stats'|'summary'>&Partial<Pick<HeaderSnapshot,'projectId'|'taskId'|'status'>>;
interface NativeOwnerHeaderActions {refresh:()=>void;canRefresh:boolean;additional:readonly HTMLElement[];isCurrent:()=>boolean}
const headerUuid=(v:unknown):v is string=>typeof v==='string'&&v!=='00000000-0000-0000-0000-000000000000'&&/^[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}$/.test(v);
const headerDecimal=(v:unknown):v is string=>typeof v==='string'&&/^[1-9][0-9]{0,19}$/.test(v)&&BigInt(v)<=18446744073709551615n;
export function taskReference(s:Omit<HeaderSnapshot,'status'|'todos'>&{status?:TaskState},coordinator?:CoordinatorSnapshot):TaskReference|undefined {
  if(coordinator?.main){const m=coordinator.main;if(s.projectId!==coordinator.projectId||s.taskId!==m.conversationId||!headerUuid(coordinator.projectId)||!headerUuid(m.conversationId)||coordinator.projectId===m.conversationId||!headerDecimal(coordinator.generation)||!headerDecimal(m.revision))return;
    return {version:1,kind:'coordinator',projectId:coordinator.projectId,projectGeneration:coordinator.generation,conversationId:m.conversationId,mainRevision:m.revision,title:m.title??m.name,role:'coordinator',...(m.summary?{summary:m.summary}:{})}}
  const p=s.progress;if(p?.selection!=='task'||!headerUuid(s.projectId)||!headerUuid(s.taskId)||s.projectId===s.taskId||!headerDecimal(p.projectGeneration)||!headerDecimal(p.taskRevision)||!s.status)return;
  const summary=p.committedSummary,role=p.actualAgent?.role??s.role??p.assignedRole?.role;
  return {version:1,kind:'task',projectId:s.projectId,projectGeneration:p.projectGeneration,taskId:s.taskId,taskRevision:p.taskRevision,title:taskDisplayTitle(s.taskTitle,p.permanentTitle),...(role?{role}:{}),...(summary?.legacyText===false&&Array.from(summary.overview).length<=128?{summary:summary.overview}:{}),status:s.status};
}
export const TASK_REFERENCE_MIME='application/vnd.litshop.task-ref+json';
export function taskReferenceText(ref:TaskReference):string {
  const bytes=new TextEncoder().encode(JSON.stringify(ref));let binary='';for(const byte of bytes)binary+=String.fromCharCode(byte);
  return 'litshop-task-ref:v1:'+btoa(binary).replace(/\+/g,'-').replace(/\//g,'_').replace(/=+$/,'');
}
/** Clipboard writes only requested by the user. A native consumer must still
 * validate and resolve the reference; this workbench has no resolver RPC. */
export async function copyTaskReference(ref:TaskReference,clipboard:Clipboard):Promise<void>{
 const text=taskReferenceText(ref),mime='web '+TASK_REFERENCE_MIME;
 if(typeof ClipboardItem!=='undefined'&&typeof ClipboardItem.supports==='function'&&ClipboardItem.supports(mime)&&typeof clipboard.write==='function'){
  try{await clipboard.write([new ClipboardItem({'text/plain':new Blob([text],{type:'text/plain'}),[mime]:new Blob([JSON.stringify(ref)],{type:TASK_REFERENCE_MIME})})]);return}catch{/* Some hosts forbid custom formats; retain portable text. */}
 }
 await clipboard.writeText(text);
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
// The footer has a stable shape even before a provider is attached, but
// an unavailable capability never becomes a writable control or a zero.
export function composerStatistics(stats:Statistics|undefined,execution:ObservedExecution|undefined,history:CoordinatorHistorySnapshot|undefined,locale:'zh-CN'|'en-US'='zh-CN'){
  const en=locale==='en-US',recorded=!stats&&(execution!==undefined||history?.availability==='available');
  const rounds=stats?.rounds??(!stats?(execution?.linkedPhysicalTurns?execution.linkedPhysicalTurns:history?.availability==='available'&&!history.hasMore?history.totalTurns:undefined):undefined);
  const tools=stats?.toolCalls??(!stats?execution?.distinctObservedToolCalls:undefined);
  const speed=stats?.currentTps;
  const text=(en?'Turns ':'轮次 ')+(rounds??'—')+' · '+(en?'Tools ':'工具 ')+(tools??'—')+' · '+(en?'Speed ':'速度 ')+(speed===undefined?'—':formatDecimal(speed))+' TPS';
  return {text,detail:recorded?(en?'Archived physical turns and distinct observed tool calls; not live totals':'归档物理轮次与已观测的不重复工具调用；非实时总量'):(en?'Live provider counters; — means not reported':'实时会话统计；— 表示未报告')};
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
export function recordedHistoryAvailabilityLabel(availability:CoordinatorHistorySnapshot['availability']|undefined):string|undefined{
 return availability==='missing'?'记录缺失':availability==='unavailable'?'记录不可用':undefined;
}
// The native owner WebView does not carry a ResearchSnapshot identity or a
// ResearchHost command route. Reuse only chrome: its already-decoded owner
// view and exact local revision callback retain the separate native authority.
type ComposerData=Pick<ResearchSnapshot,'locale'|'progress'|'canSend'|'canStop'|'canAttach'|'canVoice'|'voiceActive'|'contextChoices'|'contexts'|'queueModes'|'attachments'|'agents'|'models'|'thinking'|'policy'|'stats'>;
export interface NativeOwnerComposerMount {
 readonly view:NativeResearchView;
 readonly draft:string;
 readonly isCurrent:()=>boolean;
 readonly onDraft:(value:string)=>void;
 readonly onIntent:(operation:Extract<NativeResearchOperation,'send'|'stop'|'newtask'|'start'|'close'>,text?:string)=>void;
 readonly rerender:()=>void;
 readonly statusHint:string;
}
// Normalize actual host rights only; existing VS Code native-owning chrome
// and private desktop task port both render the very same composer DOM.
interface ComposerOwnerBinding {
 readonly identity:object;readonly locale:'zh-CN'|'en-US';readonly draft:string;
 readonly busy:boolean;readonly readOnly:boolean;readonly canStart:boolean;readonly canClose:boolean;readonly canReplaceTask:boolean;
 readonly isCurrent:()=>boolean;readonly onDraft:(value:string)=>void;
 readonly onIntent:(operation:Extract<NativeResearchOperation,'send'|'stop'|'newtask'|'start'|'close'>,text?:string)=>void;
 readonly operation:(value:string)=>'send'|'newtask'|undefined;readonly statusHint:string;readonly desktop?:boolean;
}
export class ResearchView {
  private snapshot?:ResearchSnapshot;
  private nativeChromeRender?:()=>void;
  private nativeComposerSubmitted?:object;
  private nativeTask?:NativeTaskController;
  private coordinator?:CoordinatorSnapshot;
  private coordinatorHistory?:CoordinatorHistorySnapshot;
  private taskHistory?:TaskHistorySnapshot;
  private handoffs?:HandoffHistory;private handoffExpanded=new Set<string>();private handoffDetails=new Map<string,HandoffDetail>();private handoffPending=new Set<string>();private handoffFailed=new Set<string>();
  private offeredCoordinator?:CoordinatorSnapshot;
  private documentPanel?:ArtifactTabPanel;
  private overlay?:'progress';
  private headerExpanded=true;
  private renderedComposerScope?:string;
  private releaseStatsAnchor?:()=>void;
  private statsDialog?:ReturnType<typeof createApiStatisticsPanel>;
  private activeTab:'work'|'activity'='work';
  private popupBinding?:ReturnType<typeof bindComposerPopup>;
  private panel?:'policy'|'usage'|'agent'|'model'|'thinking'|'queue'|'context'|'quota'|'balance'|'capabilities';
  private drafts=new Map<string,string>();
  private request=0;
  private pendingSubmissions=new Map<string,{requestId:string;text:string}>();
  private cardDetails?:TaskCardHover;private evidenceDialog?:ReturnType<typeof createEvidenceDialog>;
  constructor(private readonly root:HTMLElement,private readonly host:ResearchHost,private readonly iconBase=new URL('icons/',import.meta.url),loadDetails?:TaskCardDetailLoader,private readonly selectMain?:(projectId:string,viewRevision:number,conversationId:string,mainRevision:string)=>void,private readonly navigateHandoff?:(query:HandoffNavigation)=>void,private readonly loadHandoffDetail?:(query:HandoffDetailQuery)=>Promise<unknown>,private readonly evidenceLoader?:EvidenceLoader){if(loadDetails)this.cardDetails=new TaskCardHover(root.ownerDocument,loadDetails,()=>this.snapshot?.locale??'zh-CN')}
  /** Actual physical host opt-in only. Ordinary read/preview constructors
   * never supply this port; it is not a global message or HTTP mutation API. */
  attachNativeTaskPort(port:NativeTaskPort):boolean{
    if(this.nativeTask||this.nativeChromeRender)return false;
    this.nativeTask=new NativeTaskController(port,()=>this.render());this.bindNativeReadSelection();this.render();return true;
  }
  detachNativeTaskPort():void{this.nativeTask?.dispose();this.nativeTask=undefined;this.render()}
  applyNativeTaskSnapshot(value:unknown):boolean{return this.nativeTask?.apply(value)??false}
  clearNativeTaskSnapshot():void{this.nativeTask?.invalidate()}
  // The physical workbench may invoke this from its explicit row-click
  // handler, after obtaining the actual retained read selection. Never on poll.
  selectNativeTask():Promise<boolean>{return this.nativeTask?.select()??Promise.resolve(false)}
  private bindNativeReadSelection(){
    const c=this.coordinator,m=c?.main,s=this.snapshot,p=s?.progress;
    const selection=c&&m?decodeNativeTaskSelection({kind:'coordinator',projectId:c.projectId,generation:c.generation,viewRevision:c.viewRevision,conversationId:m.conversationId,mainRevision:m.revision}):
      s&&p?.selection==='task'?decodeNativeTaskSelection({kind:'task',projectId:s.projectId,generation:p.projectGeneration,viewRevision:s.revision,taskId:s.taskId,taskRevision:p.taskRevision}):undefined;
    this.nativeTask?.bind(selection)
  }
  private mainComposer(s:ComposerData):HTMLElement{
    if(!this.nativeTask)return this.composer(s);
    const locale=s.locale??(this.root.ownerDocument?.documentElement?.lang==='en-US'?'en-US':'zh-CN');
    const task=this.nativeTask?.ui(locale);if(!task)return this.composer(s);
    const owner:ComposerOwnerBinding={identity:task.identity,locale,draft:task.draft,busy:task.busy,readOnly:task.readOnly,
      canStart:task.canConnect,canClose:task.canClose,canReplaceTask:false,isCurrent:task.isCurrent,onDraft:task.onDraft,
      onIntent:(op,text)=>{if(op==='start')task.onIntent('connect');else if(op==='send'||op==='stop'||op==='close')task.onIntent(op,text)},operation:task.operation,statusHint:task.statusHint,desktop:true};
    // Unknown provider settings/telemetry remain neutral. No historical task
    // profile or read-only archive statistics are repurposed as live facts.
    return this.composer({locale,canSend:task.canSend,canStop:task.canStop,canAttach:false,attachments:[],queueModes:[]},owner);
  }
  applyHostMessage(raw:unknown):boolean {
    const m=decodeHostMessage(raw);if(!m)return false;
    if(m.type==='research.clear'){this.popupBinding?.dispose();this.popupBinding=undefined;this.renderedComposerScope=undefined;this.evidenceDialog?.dispose();this.evidenceDialog=undefined;this.cardDetails?.invalidate();this.documentPanel?.clear();this.coordinator=undefined;this.coordinatorHistory=undefined;this.taskHistory=undefined;this.resetHandoffs();this.offeredCoordinator=undefined;this.snapshot=undefined;this.bindNativeReadSelection();this.overlay=undefined;this.panel=undefined;this.closeStatistics(false);this.root.replaceChildren();return true}
    const old=this.snapshot,s=m.snapshot;
    if(old&&old.projectId===s.projectId&&old.taskId===s.taskId&&s.revision<=old.revision)return false;
    if(old&&old.projectId===s.projectId&&old.progress?.projectGeneration===s.progress?.projectGeneration&&old.progress?.selection==='project'&&s.progress?.selection==='project'){this.evidenceDialog?.invalidate();}
    else{this.evidenceDialog?.dispose();this.evidenceDialog=undefined;}
    this.coordinator=undefined;this.coordinatorHistory=undefined;this.taskHistory=undefined;this.resetHandoffs();this.offeredCoordinator=undefined;
    if(!old||old.projectId!==s.projectId||old.taskId!==s.taskId||old.progress?.projectGeneration!==s.progress?.projectGeneration){this.overlay=undefined;this.panel=undefined;this.headerExpanded=true;this.closeStatistics(false);this.activeTab='work'}
    const key=this.key(s),pending=this.pendingSubmissions.get(key);
    if(pending&&s.submissionResult?.requestId===pending.requestId){
      if(s.submissionResult.accepted&&this.drafts.get(key)===pending.text)this.drafts.delete(key);
      this.pendingSubmissions.delete(key);
    }
    if(!old||old.projectId!==s.projectId||old.taskId!==s.taskId||old.revision!==s.revision||old.progress?.projectGeneration!==s.progress?.projectGeneration)this.cardDetails?.invalidate();this.snapshot=s;this.bindNativeReadSelection();this.documentPanel?.retain(s);this.render();return true;
  }
  applyTaskHistory(value:unknown):boolean{
    const history=decodeTaskHistory(value),s=this.snapshot,p=s?.progress;
    if(!history||!s||p?.selection!=='task'||history.projectId!==s.projectId||history.generation!==p.projectGeneration||history.viewRevision!==s.revision||history.taskId!==s.taskId||history.attemptId!==p.lastAttemptId||!p.attempts?.some(a=>a.id===history.attemptId))return false;
    this.taskHistory=history;this.render();return true;
  }
  private resetHandoffs(){this.handoffs=undefined;this.handoffExpanded.clear();this.handoffDetails.clear();this.handoffPending.clear();this.handoffFailed.clear()}
  applyHandoffHistory(value:unknown):boolean{
    const h=decodeHandoffHistory(value),s=this.snapshot,c=this.coordinator;
    if(!h)return false;
    const matching=s?.progress?.selection==='task'?h.projectId===s.projectId&&h.generation===s.progress.projectGeneration&&h.viewRevision===s.revision&&h.participant.kind==='task'&&h.participant.id===s.taskId:c?.main?h.projectId===c.projectId&&h.generation===c.generation&&h.viewRevision===c.viewRevision&&h.participant.kind==='coordinator'&&h.participant.id===c.main.conversationId:false;
    if(!matching)return false;this.resetHandoffs();this.handoffs=h;this.render();return true;
  }
  private handoffCard(row:HandoffRow){
    const history=this.handoffs!,query:HandoffDetailQuery={projectId:history.projectId,generation:history.generation,viewRevision:history.viewRevision,participant:history.participant,eventId:row.eventId};
    const expanded=this.handoffExpanded.has(row.eventId);
    return renderHandoffCard(row,this.snapshot?.locale??(document.documentElement.lang==='en-US'?'en-US':'zh-CN'),this.iconBase,{
      expanded,detail:this.handoffDetails.get(row.eventId),loading:this.handoffPending.has(row.eventId),failed:this.handoffFailed.has(row.eventId),
      navigate:this.navigateHandoff?e=>{if(this.handoffs===history&&e.id===counterpart(row).id)this.navigateHandoff!({...query,target:{kind:e.kind,id:e.id}})}:undefined,
      toggle:this.loadHandoffDetail?()=>{
        if(this.handoffs!==history)return;
        if(this.handoffExpanded.has(row.eventId)){this.handoffExpanded.delete(row.eventId);this.render();return}
        this.handoffExpanded.add(row.eventId);
        if(!this.handoffDetails.has(row.eventId)&&!this.handoffPending.has(row.eventId)){
          this.handoffPending.add(row.eventId);this.handoffFailed.delete(row.eventId);
          void this.loadHandoffDetail!(query).then(raw=>{if(this.handoffs!==history)return;const detail=decodeHandoffDetail(raw,query,row);if(detail)this.handoffDetails.set(row.eventId,detail);else this.handoffFailed.add(row.eventId)}).catch(()=>{if(this.handoffs===history)this.handoffFailed.add(row.eventId)}).finally(()=>{if(this.handoffs===history){this.handoffPending.delete(row.eventId);this.render()}});
        }this.render();
      }:undefined
    });
  }
  private handoffRows(conversation:HTMLElement){for(const row of this.handoffs?.rows??[])conversation.append(this.handoffCard(row));if(this.handoffs?.hasMore)conversation.append(el('small','projection-more','仅显示已完整读取的交接记录'))}
  offerCoordinator(value:unknown):boolean{
    const next=decodeCoordinatorSnapshot(value),snapshot=this.snapshot;if(!next?.main||!snapshot||snapshot.progress?.selection!=='project'||next.projectId!==snapshot.projectId||next.viewRevision!==snapshot.revision||snapshot.progress.projectGeneration!==next.generation)return false;
    this.offeredCoordinator=next;this.activeTab='activity';this.render();return true;
  }
  applyCoordinatorSnapshot(value:unknown,historyValue?:unknown):boolean{
    const next=decodeCoordinatorSnapshot(value);if(!next?.main)return false;const history=historyValue===undefined?undefined:decodeCoordinatorHistory(historyValue);
    if(historyValue!==undefined&&(!history||history.projectId!==next.projectId||history.generation!==next.generation||history.viewRevision!==next.viewRevision||history.conversationId!==next.main.conversationId||history.mainRevision!==next.main.revision))return false;
    if(!this.coordinator||this.coordinator.main?.conversationId!==next.main.conversationId){this.overlay=undefined;this.panel=undefined;this.headerExpanded=true;this.closeStatistics(false);this.activeTab='work'}
    this.evidenceDialog?.dispose();this.evidenceDialog=undefined;this.cardDetails?.invalidate();this.snapshot=undefined;this.documentPanel?.clear();this.coordinator=next;this.coordinatorHistory=history;this.taskHistory=undefined;this.resetHandoffs();this.bindNativeReadSelection();this.render();return true;
  }
  // Native artifact owners can publish a bounded, verified document through
  // this separately scoped seam. The ordinary read-only HTTP adapter never
  // calls it and has no document capability or sandboxed renderer.
  async applyArtifactDocument(value:unknown):Promise<boolean>{
    const snapshot=this.snapshot;if(!snapshot)return false;const doc=await validateArtifactDocument(snapshot,value);
    if(!doc||this.snapshot!==snapshot)return false;
    this.documentPanel??=new ArtifactTabPanel(()=>this.render(),this.iconBase);
    return this.documentPanel.show(doc,snapshot);
  }
  private key(s:Pick<ResearchSnapshot,'projectId'|'taskId'>|undefined=this.snapshot){return s?s.projectId+'/'+s.taskId:''}
  private intent(command:Command,beforeSend?:(id:string)=>void){const s=this.snapshot;if(!s)return;
    const requestId='webview-'+(++this.request);beforeSend?.(requestId);
    this.host.send({version:1,type:'research.intent',projectId:s.projectId,taskId:s.taskId,expectedRevision:s.revision,requestId,command});
  }
  /** A host that definitively did not dispatch this exact draft can release
   * its local pending marker. Never use this for an uncertain transport. */
  rejectUnsent(intent:CommandEnvelope):boolean{
    const s=this.snapshot;if(!s||intent.command.kind!=='submit'||intent.projectId!==s.projectId||intent.taskId!==s.taskId)return false;
    const key=this.key(s),pending=this.pendingSubmissions.get(key);
    if(!pending||pending.requestId!==intent.requestId||pending.text!==intent.command.text)return false;
    this.pendingSubmissions.delete(key);this.render();return true;
  }
  private glyph(name:string){const img=el('img','glyph');img.alt='';img.setAttribute('aria-hidden','true');img.src=new URL(name+'.svg',this.iconBase).href;return img}
  private iconButton(name:string,label:string,action:()=>void,disabled=false){const b=button('','iconbtn',action);b.title=label;b.setAttribute('aria-label',label);b.disabled=disabled;b.append(this.glyph(name));return b}
  private toggle(panel:typeof this.panel){
    if(this.panel===panel&&this.popupBinding){this.popupBinding.close(true);return}
    this.panel=panel;this.render();
    this.root.querySelector<HTMLButtonElement>('.composer-shell button[aria-expanded="true"]')?.focus({preventScroll:true});
  }
  private bindPopup(){
    this.popupBinding?.dispose();this.popupBinding=undefined;
    const shell=this.root.querySelector<HTMLElement>('.composer-shell'),trigger=shell?.querySelector<HTMLButtonElement>('button[aria-expanded="true"]');
    const popup=trigger?.parentElement?.querySelector<HTMLElement>(':scope > .popup');
    if(shell&&trigger&&popup)this.popupBinding=bindComposerPopup(shell,trigger,popup,()=>{this.panel=undefined;this.popupBinding=undefined});
    else this.panel=undefined;
  }
  private popupHadFocus(scope:string){
    if(this.renderedComposerScope!==scope||!this.panel)return false;
    const active=this.root.ownerDocument.activeElement;
    const trigger=this.root.querySelector<HTMLButtonElement>('.composer-shell button[aria-expanded="true"]');
    return !!trigger&&(trigger===active||!!trigger.parentElement?.querySelector(':scope > .popup')?.contains(active));
  }
  private restorePopupFocus(hadFocus:boolean){
    // A new host revision can replace a sensitive action; return focus to
    // the local opener, never to whatever action is now at the old index.
    if(hadFocus&&!this.statsDialog?.open)this.root.querySelector<HTMLButtonElement>('.composer-shell button[aria-expanded="true"]:not(:disabled)')?.focus({preventScroll:true});
  }
  private switchOverlay(overlay:typeof this.overlay){this.overlay=this.overlay===overlay?undefined:overlay;this.closeStatistics(false);this.render()}
  private ring(used:number,total:number,mini=true){const r=el('span',mini?'ring mini-ring':'ring');r.style.setProperty('--used',Math.max(0,Math.min(100,total?used/total*100:0))+'%');return r}
  private todoCounts(s:TodoChromeSnapshot):ProgressCounts {
    return deriveTodoDisclosure(s).counts;
  }
  private progressEdge(counts:ProgressCounts){
    if(counts.total<=0||counts.done===counts.total)return undefined;
    const edge=el('div','task-progress-edge');edge.setAttribute('aria-hidden','true');const fill=el('span');fill.style.width=Math.max(0,Math.min(100,100*counts.done/counts.total))+'%';edge.append(fill);return edge;
  }
  private todoOverlay(s:TodoChromeSnapshot,inline=false,exactCounts?:ProgressCounts){
    const box=el('div',inline?'todo-content progress-inline':'todo-content progress-overlay');box.setAttribute('role','region');box.setAttribute('aria-label','研究进度');
    const p=s.progress;
    if(p?.selection==='task'){
      const group=el('div','todo-record-summary');
      const fields=[p.times?.startedMs===undefined?undefined:'开始 '+fullTime(p.times.startedMs),p.times?.endedMs===undefined?undefined:'结束 '+fullTime(p.times.endedMs),p.effectiveWork?.measuredMs===undefined?undefined:'工作 '+this.workText(p.effectiveWork),p.execution?.linkedWallMs===undefined?undefined:'已链接历时 '+duration(p.execution.linkedWallMs),p.execution?.linkedPhysicalTurns===undefined?undefined:'轮次 '+p.execution.linkedPhysicalTurns,p.execution?.toolRounds===undefined?undefined:'工具轮次 '+p.execution.toolRounds,p.execution?.distinctObservedToolCalls===undefined?undefined:'工具调用 '+p.execution.distinctObservedToolCalls].filter(Boolean);
      if(fields.length){group.append(el('span','todo-time',fields.join(' · ')));box.append(group)}
    }
    const list=el('div','todo-record-list');list.setAttribute('role','list');
    for(const item of s.todos){
      const row=el('div','todo-record todo-'+item.status);row.setAttribute('role','listitem');const heading=el('div','todo-record-head');const label=el('span','progress-label');
      if(item.status==='done')label.append(this.glyph('check'));else label.append(el('span','todo-dot '+(item.status==='pending'?'waiting':'')));
      label.append(el('span','progress-text',item.title));heading.append(label,el('span','todo-state',stateLabels[item.status]));row.append(heading);
      const vals=[item.startMs===undefined?undefined:'开始 '+time(item.startMs),item.endMs===undefined?undefined:'结束 '+time(item.endMs),item.invalidatedMs===undefined?undefined:'失效 '+time(item.invalidatedMs),item.elapsedMs===undefined?undefined:'历时 '+duration(item.elapsedMs),item.effectiveWork?.measuredMs===undefined?undefined:'工作 '+this.workText(item.effectiveWork),item.rounds===undefined?undefined:'轮次 '+item.rounds,item.toolCalls===undefined?undefined:'工具 '+item.toolCalls].filter(Boolean);
      if(vals.length)row.append(el('span','todo-time',vals.join(' · ')));if(item.reason)row.append(el('span','invalid-reason',item.reason));list.append(row);
    }box.append(list);if(s.progress?.hasMoreTodos)box.append(el('small','projection-more','仅显示已加载事项'));const edge=this.progressEdge(exactCounts??this.todoCounts(s));if(edge&&!inline)box.append(edge);return box;
  }
  private workText(work?:EffectiveWork){return work?.measuredMs===undefined?'—':duration(work.measuredMs)+(work.coverage==='partial'?'（部分）':'')}
  private countLabel(counts:ProgressCounts){const cap=el('span','projection-count');cap.append(el('span','',counts.done+'/'+counts.total));return cap}
  private appendMetric(where:HTMLElement,label:string,value:string|undefined){if(value!==undefined){const row=el('span','projection-metric');row.append(el('span','projection-label',label),el('span','',value));where.append(row)}}
  private taskMeta(status:TaskState,times?:ProgressTimes,agent?:ActualAgent,work?:EffectiveWork,resultUsable?:boolean){
    const box=el('div','projection-meta');box.append(el('span','projection-status status-'+status,taskStates[status]));
    if(agent){if(agent.role){const g=this.glyph('agent-'+agent.role);g.title=roleNames[agent.role];box.append(g)}this.appendMetric(box,'',agent.name+(agent.roleName?' · '+agent.roleName:''))}
    if(times){for(const [k,label] of [['claimedMs','领取'],['startedMs','开始'],['endedMs','结束'],['invalidatedMs','失效']] as const){const ms=times[k];if(ms!==undefined)this.appendMetric(box,label,fullTime(ms))}if(times.attemptCount!==undefined)this.appendMetric(box,'尝试',String(times.attemptCount))}
    if(work?.measuredMs!==undefined){const row=el('span','projection-metric');row.title='已观测的本地工具区间之并集，不含未测得的 Agent 时间';row.append(el('span','projection-label',progressLabels(this.snapshot?.locale).work),el('span','',this.workText(work)));box.append(row)}
    if(resultUsable!==undefined)this.appendMetric(box,'结果',resultUsable?'可用':'不可用');return box;
  }
  private turnMeta(turn?:RecordedTurn){
    if(!turn)return undefined;const box=el('div','projection-turn');const top=el('div','projection-meta');
    const statuses={completed:'完成',cancelled:'取消',failed:'失败',interrupted:'中断',cancelled_before_dispatch:'发送前取消'};const bases={provider_turn:'供应商单轮',observed_model_calls:'观测模型调用',legacy_response_unknown_scope:'旧记录（范围未知）',unreported:'未报告'};
    top.append(el('span','projection-label','最近记录轮次 '+turn.turn+' · '+statuses[turn.outcome]));this.appendMetric(top,'开始',fullTime(turn.startedMs));this.appendMetric(top,'结束',fullTime(turn.endedMs));this.appendMetric(top,progressLabels(this.snapshot?.locale).elapsed,duration(turn.elapsedMs));this.appendMetric(top,'模型调用',String(turn.observedModelCalls));box.append(top);
    const metrics=el('div','projection-meta');const st=turn.stats;
    this.appendMetric(metrics,'Token 口径',bases[turn.tokenBasis]);
    if(turn.inputTotal!==undefined)this.appendMetric(metrics,'Input',formatTokens(turn.inputTotal));
    if(st){for(const [k,label] of [['read','Read'],['write','Write'],['readCache','Read cache'],['writeCache','Write cache']] as const)if(st[k]!==undefined)this.appendMetric(metrics,label,formatTokens(st[k]!));
      for(const [k,label] of [['rounds','工具轮次'],['toolCalls','工具调用']] as const)if(st[k]!==undefined)this.appendMetric(metrics,label,String(st[k]));
      for(const [k,label] of [['averageTps','TPS'],['peakTps','最高 TPS'],['rpm','RPM'],['cacheHitPercent','缓存命中']] as const)if(st[k]!==undefined)this.appendMetric(metrics,label,formatDecimal(st[k]!)+(k==='cacheHitPercent'?'%':''));}
    const tool=(title:string,counts?:ToolCounts)=>{if(!counts)return;this.appendMetric(metrics,title,counts.started+' / '+counts.completed+' / '+counts.failed+' / '+counts.denied+' / '+counts.unresolved)};tool('Provider 工具（始/完/败/拒/未决）',turn.providerTools);tool('Native 工具（始/完/败/拒/未决）',turn.nativeTools);if(turn.toolCountsTruncated)metrics.append(el('small','projection-label','工具记录不完整'));box.append(metrics);return box;
  }
  private progressView(s:ResearchSnapshot){
    const p=s.progress!;const section=el('section','recorded-progress');section.setAttribute('aria-label','研究记录');
    if(p.selection==='project'){
      const offer=this.offeredCoordinator,main=offer?.main;if(main&&offer&&this.selectMain){
        const row=el('div','projection-record'),entry=button('','task-text-trigger',()=>this.selectMain?.(offer.projectId,offer.viewRevision,main.conversationId,main.revision));entry.append(this.glyph('agent-coordinator'),el('span','',main.title??main.name));row.append(entry,this.countLabel(main.todoCounts));if(main.summary)row.append(el('div','summary-overview',main.summary));section.append(row);
      }
      const overall=el('div','projection-section-title');overall.append(el('span','','研究进度'),this.countLabel(p.taskCounts));
      if(p.canReadEvidence&&p.projectGeneration&&this.evidenceLoader){const b=this.iconButton('lit-unit','关联文献',()=>{if(this.snapshot!==s||!this.evidenceLoader||!p.projectGeneration)return;this.evidenceDialog?.dispose();const result=createEvidenceDialog(this.root.ownerDocument,{projectId:s.projectId,generation:p.projectGeneration,viewRevision:s.revision},this.evidenceLoader,s.locale??'zh-CN');this.evidenceDialog=result;this.root.ownerDocument.body.append(result.dialog);result.dialog.showModal();result.start();});overall.append(b)}
      section.append(overall);
      const tasks=p.tasks??[];const byId=new Map(tasks.map(t=>[t.id,t]));const ancestors=(task:ProgressTaskRow)=>{const seen=new Set([task.id]);let depth=0,id=task.parentId;while(id&&byId.has(id)&&!seen.has(id)&&depth<16){seen.add(id);depth++;id=byId.get(id)?.parentId}return depth};
      const tree=el('div','projection-task-tree');tree.setAttribute('role','list');const emitted=new Set<string>();
      const emit=(task:ProgressTaskRow)=>{if(emitted.has(task.id))return;emitted.add(task.id);const row=el('div','projection-record');row.setAttribute('role','listitem');row.style.paddingInlineStart=Math.min(ancestors(task)*16,64)+'px';
       const heading=el('div','projection-section-title'),taskLabel=p.canSelectTask?button(taskDisplayTitle(task.title,task.permanentTitle),'task-text-trigger',()=>this.intent({kind:'select_task',taskId:task.id})):el('span','',taskDisplayTitle(task.title,task.permanentTitle));heading.append(taskLabel,this.countLabel(task.todoCounts));row.append(heading,this.taskMeta(task.status,task.times,task.actualAgent,task.effectiveWork,task.resultUsable));if(this.cardDetails&&p.projectGeneration)this.cardDetails.bind(taskLabel,()=>{const current=this.snapshot,cp=current?.progress,detailTask=cp?.tasks?.find(t=>t.id===task.id);if(!current||current.taskId!==current.projectId||cp?.selection!=='project'||!cp.projectGeneration||!detailTask)return;return {projectId:current.projectId,generation:cp.projectGeneration,revision:current.revision,taskId:detailTask.id,...(detailTask.taskRevision?{taskRevision:detailTask.taskRevision}:{})}},()=>task.title);
       if(task.blockedBy?.length){const labels=task.blockedBy.map(id=>byId.get(id)?.title).filter(Boolean);row.append(el('small','projection-label','等待 '+labels.join('，')))}const t=this.turnMeta(task.latestTurn);if(t)row.append(t);tree.append(row);for(const child of tasks.filter(t=>t.parentId===task.id))emit(child)};
      for(const task of tasks)if(!task.parentId||!byId.has(task.parentId))emit(task);for(const task of tasks)emit(task);section.append(tree);if(p.hasMoreTasks)section.append(el('small','projection-more','仅显示已加载任务'));
    }else section.append(this.taskMeta(s.status,p.times,p.actualAgent,p.effectiveWork));
    const todo=el('div','projection-section-title');todo.append(el('span','',progressLabels(s.locale).table),this.countLabel(p.todoCounts));section.append(todo);if(s.todos.length)section.append(this.todoOverlay(s,true));
    if(!s.todos.length&&p.hasMoreTodos)section.append(el('small','projection-more','事项未加载'));
    if(p.selection==='task'){
      const top=this.turnMeta(p.latestTurn);if(top)section.append(top);
      if(p.attempts?.length){section.append(el('div','projection-section-title','尝试记录'));for(const attempt of p.attempts){const row=el('div','projection-record');row.append(this.taskMeta(attempt.status,attempt.times,attempt.actualAgent,attempt.effectiveWork));const turn=this.turnMeta(attempt.latestTurn);if(turn&&attempt.latestTurn?.attemptId!==p.latestTurn?.attemptId)row.append(turn);section.append(row)}}
      if(p.hasMoreAttempts)section.append(el('small','projection-more','仅显示已加载尝试'));
    }const artifacts=this.artifacts(s);if(artifacts)section.append(artifacts);return section;
  }
  private choiceControl(field:'agent'|'model'|'thinking',group:ChoiceGroup|undefined,iconName:string,label:string,isCurrent:()=>boolean,detail='',owner?:ComposerOwnerBinding){
    const ownerAction=field==='agent'&&owner?(owner.canStart?'start':owner.canClose?'close':undefined):undefined;
    const enabled=isCurrent()&&(!!ownerAction||group?.selectable!==false&&!!group?.choices.length),current=group?.choices.find(c=>c.id===group.currentId);
    const b=button('','meta-control menu-trigger',()=>{if(enabled&&isCurrent())this.toggle(field)});b.disabled=!enabled;b.dataset.field=field;b.title=label+'：'+(current?.label??(enabled?'未选':'不可用'))+detail;b.setAttribute('aria-label',label);b.setAttribute('aria-expanded',String(enabled&&this.panel===field));
    b.append(el('span','wide-value',current?.label??label+' —'));const narrow=el('span','narrow-value');narrow.append(this.glyph(iconName));b.append(narrow);
    const wrap=el('div','dropdown up');wrap.append(b);if(enabled&&this.panel===field){const menu=el('div','popup');menu.setAttribute('role','menu');if(ownerAction&&owner){const zh=owner.locale!=='en-US',label=ownerAction==='start'?(zh?'连接 Agent':'Connect Agent'):(zh?'断开连接':'Disconnect');const item=button(label,'ghost',()=>{if(!isCurrent())return;this.panel=undefined;owner.onIntent(ownerAction)});item.setAttribute('aria-label',label);menu.append(item)}else for(const c of group!.choices)menu.append(button(c.label,'ghost',()=>{if(!isCurrent())return;this.panel=undefined;this.intent({kind:'choose',field,id:c.id});this.render()}));wrap.append(menu)}return wrap;
  }
  private modelHover(stats:Statistics|undefined,locale?:'zh-CN'|'en-US'){
    // The WebView contract has actual current context size only. No model
    // catalogue guess, maximum output or capabilities from a different actor.
    const zh=locale!=='en-US',size=stats?.context?.size;
    const window=size!==undefined?formatTokens(size):'—';
    return '\n'+(zh?'上下文窗口：':'Context window: ')+window+'\n'+(zh?'最大输出：—\n能力：—':'Max output: —\nCapabilities: —');
  }
  private usagePanel(stats:Statistics|undefined,locale?:'zh-CN'|'en-US'){
    // Only actual context usage and the four requested categories. Other
    // recorded statistics retain their separate existing presentation.
    const zh=locale!=='en-US',context=stats?.context;
    const wrap=el('div','popup usage-panel align-right'),breakdown=el('dl','context-breakdown');
    const row=(k:string,v:number|undefined)=>breakdown.append(el('dt','',k),el('dd','',v===undefined?'—':formatTokens(v)));
    wrap.append(el('div','context-usage-heading',zh?'上下文占用':'Context usage'),el('b','',context?formatTokens(context.used)+' / '+formatTokens(context.size):'— / —'));
    if(context){const bar=el('div','usagebar'),fill=el('span');fill.style.width=Math.max(0,Math.min(100,context.used/context.size*100))+'%';bar.append(fill);wrap.append(bar)}
    row(zh?'工具':'Tools',context?.tools);row(zh?'对话':'Conversation',context?.conversation);
    row(zh?'系统提示词':'System prompt',context?.systemPrompt);row('MCP',context?.mcp);
    wrap.append(breakdown);return wrap;
  }
  private policyPanel(s:Pick<ResearchSnapshot,'policy'>){
    const p=s.policy;if(!p)return undefined;const pop=el('div','popup policy-panel');pop.setAttribute('role','group');pop.setAttribute('aria-label','项目授权');
    const mode=el('div','policy-modes');
    for(const m of p.allowedModes){const b=button(modeLabels[m],'flat',()=>this.intent({kind:'set_mode',mode:m}));b.setAttribute('aria-pressed',String(m===p.mode));mode.append(b)}
    pop.append(mode);const grid=el('div','policy-scope-grid');for(const label of ['操作','项目内','项目外'])grid.append(el('span','policy-scope-caption',label));
    for(const row of p.rows){grid.append(el('div','policy-kind',operations[row.operation]));for(const scope of ['inside','outside'] as const){const label=el('label');const input=el('input');input.type='checkbox';input.checked=row[scope];input.disabled=!row.editable;input.setAttribute('aria-label',operations[row.operation]+' '+(scope==='inside'?'项目内':'项目外'));input.onchange=()=>{const enabled=input.checked;input.checked=row[scope];this.intent({kind:'set_policy',operation:row.operation,scope,enabled})};label.append(input);grid.append(label)}}
    pop.append(grid);return pop;
  }
  private permissionCard(s:ResearchSnapshot){const p=s.pendingPermission;if(!p)return undefined;
    const card=el('section','permission-card');card.setAttribute('role','group');card.setAttribute('aria-label',p.title);card.append(el('strong','',p.title));if(p.description)card.append(el('p','',p.description));const actions=el('div','inline');for(const o of p.options)actions.append(button(o.label,'flat',()=>this.intent({kind:'answer_permission',requestId:p.id,optionId:o.id})));card.append(actions);return card;
  }
  private artifactRow(s:ResearchSnapshot,artifact:ArtifactRef){
    const row=el('div','artifact-receipt-row');const actions=visibleArtifactActions(s,artifact);
    const preferred=artifact.kind==='source'?'open':'preview';
    const mode=actions.includes(preferred)?preferred:actions[0];
    const label=artifact.file.relativePath;
    if(mode){
      const link=button(label,'artifact-link',()=>{if(this.snapshot===s)this.intent({kind:'open_artifact',artifact,mode})});
      link.title=label;row.append(link);
    }else{const path=el('span','artifact-relative',label);path.title=label;row.append(path)}
    return row;
  }
  private artifacts(s:ResearchSnapshot){
    if(!s.artifacts?.length)return undefined;
    const list=el('div','artifact-receipts');list.setAttribute('aria-label','成果');for(const artifact of s.artifacts)list.append(this.artifactRow(s,artifact));return list;
  }
  private miniUsage(kind:'quota'|'balance',value:string|undefined,iconName:string,label:string,unreported:string){
    const wrap=el('div','dropdown up');const trigger=button('','meta-control quota-control menu-trigger',()=>{if(value!==undefined)this.toggle(kind)});trigger.disabled=value===undefined;
    trigger.title=label+' '+(value??'未报告');trigger.setAttribute('aria-label',trigger.title);trigger.setAttribute('aria-expanded',String(value!==undefined&&this.panel===kind));
    trigger.append(el('span','wide-value',value??unreported));const narrow=el('span','narrow-value');narrow.append(this.glyph(iconName));trigger.append(narrow);wrap.append(trigger);
    if(value!==undefined&&this.panel===kind){const pop=el('div','popup align-right mini-usage',label+' '+value);wrap.append(pop)}return wrap;
  }
  private composerCapabilityCard(locale?:'zh-CN'|'en-US'){
    // This WebView receives durable progress or tool-free synthetic session
    // data, NOT the current actor's reviewed frozen capability directory.
    // A missing authority-bound projection is unavailable, not an enabled
    // empty list. Never reuse global Agent settings, names or saved skills.
    const zh=locale!=='en-US';
    const card=el('div','popup composer-capability-card');
    card.setAttribute('role','group');card.setAttribute('aria-label',zh?'能力':'Capabilities');
    const tabs=el('div','composer-capability-tabs');tabs.setAttribute('role','tablist');
    tabs.setAttribute('aria-label',zh?'能力分类':'Capability categories');
    const body=el('div','composer-capability-body');body.id='composer-capability-panel';body.setAttribute('role','tabpanel');
    const names=['MCP','Subagent','Skills','Workflow'] as const;
    const controls:HTMLButtonElement[]=[];
    const select=(index:number)=>{
      controls.forEach((tab,i)=>{tab.setAttribute('aria-selected',String(i===index));tab.tabIndex=i===index?0:-1});
      body.setAttribute('aria-labelledby','composer-capability-tab-'+index);
      body.replaceChildren(el('p','composer-capability-unavailable',zh?'当前会话能力列表暂不可用':'Capability list unavailable for this session.'));
    };
    names.forEach((name,index)=>{
      const tab=button(name,'composer-capability-tab',()=>select(index));
      tab.id='composer-capability-tab-'+index;tab.setAttribute('role','tab');tab.setAttribute('aria-controls',body.id);
      tab.onmouseenter=()=>select(index);tab.onfocus=()=>select(index);
      tab.onkeydown=e=>{
        if(e.key==='ArrowLeft'||e.key==='ArrowRight'||e.key==='Home'||e.key==='End'){
          e.preventDefault();
          const target=e.key==='Home'?0:e.key==='End'?names.length-1:(index+(e.key==='ArrowRight'?1:names.length-1))%names.length;
          select(target);controls[target]?.focus();
        }
      };
      controls.push(tab);tabs.append(tab);
    });
    select(0);card.append(tabs,body);return card;
  }
  renderNativeOwnerComposer(owner:NativeOwnerComposerMount):HTMLElement {
    if(this.snapshot||this.coordinator)throw Error('Owner chrome cannot replace a research snapshot');
    this.nativeChromeRender=owner.rerender;
    // No provider telemetry exists in NativeResearchView yet. Never infer
    // choices/usage/quota/capabilities from role, history or device settings.
    const binding:ComposerOwnerBinding={identity:owner.view,locale:owner.view.locale,draft:owner.draft,busy:owner.view.busy,
      readOnly:owner.view.state.archiveFailed||!!owner.view.replacementOutcome,canStart:owner.view.state.canStart,canClose:owner.view.state.canClose,
      canReplaceTask:owner.view.canReplaceTask===true,isCurrent:owner.isCurrent,onDraft:owner.onDraft,onIntent:owner.onIntent,
      operation:value=>nativeComposerOperation(value,owner.view),statusHint:owner.statusHint};
    return this.composer({locale:owner.view.locale,canSend:owner.view.state.canSend,canStop:owner.view.state.canStop,canAttach:false,attachments:[],queueModes:[]},binding);
  }
  resetNativeOwnerChrome():void{this.panel=undefined;this.overlay=undefined;this.headerExpanded=true;this.nativeComposerSubmitted=undefined;}
  private composer(s:ComposerData,owner?:ComposerOwnerBinding){
    const live=()=>owner?owner.isCurrent()&&!owner.busy:this.snapshot===s&&(!s.progress||s.progress.transcriptAvailable);
    const ownerCoordinator=this.coordinator;
    const currentView=()=>owner?owner.isCurrent():this.snapshot===s||(!this.snapshot&&ownerCoordinator!==undefined&&this.coordinator===ownerCoordinator);
    const enabled=live(),policy=enabled?s.policy:undefined;
    const shell=el('div','composer-shell');const authority=el('div','composer-authority');
    const drop=el('div','dropdown up');const b=button('','meta-control menu-trigger',()=>{if(policy&&live())this.toggle('policy')});b.disabled=!policy;b.title='项目权限';b.setAttribute('aria-label',policy?modeLabels[policy.mode]:'项目权限：不可用');b.setAttribute('aria-expanded',String(!!policy&&this.panel==='policy'));
    const shield=el('span','narrow-value policy-shield');shield.append(this.glyph('shield'));b.append(el('span','wide-value',policy?modeLabels[policy.mode]:'授权 —'),shield);drop.append(b);if(policy&&this.panel==='policy'){const p=this.policyPanel(s);if(p)drop.append(p)}authority.append(drop);shell.append(authority);
    const comp=el('div','composer');const key=this.key();
    if(s.attachments.length){const attachments=el('div','attachments');for(const file of s.attachments){const chip=el('div','chip');const name=el('span','artifact-relative',file.relativePath);name.title=file.relativePath;chip.append(name,this.iconButton('close','移除附件',()=>{if(live())this.intent({kind:'remove_attachment',file})},!enabled));attachments.append(chip)}comp.append(attachments)}
    if(s.contexts?.length){const chips=el('div','context-chips');for(const context of s.contexts){const chip=el('div','chip');chip.append(el('span','',context.label),this.iconButton('close','移除上下文',()=>{if(live())this.intent({kind:'remove_context',id:context.id})},!enabled));chips.append(chip)}comp.append(chips)}
    const input=el('textarea');input.value=owner?owner.draft:enabled?(this.drafts.get(key)??''):'';input.rows=3;input.maxLength=owner?128*1024:65536;input.placeholder=owner?.canReplaceTask?(s.locale==='en-US'?'Enter /newtask to create a successor':'输入 /newtask 创建后继任务'):s.locale==='en-US'?'Enter message':'输入消息';input.readOnly=owner?owner.readOnly:!enabled;input.setAttribute('aria-label',s.locale==='en-US'?'Research input':'研究输入');
    // 3 actual 24px lines + 6px vertical padding, up to six lines.
    const resize=()=>{input.style.height='auto';input.style.height=Math.min(150,Math.max(78,input.scrollHeight))+'px'};
    const actions=el('div','composer-input-actions');
    const contextEnabled=enabled&&!!s.contextChoices?.length,contextDrop=el('div','dropdown up');const at=this.iconButton('at-sign','添加上下文',()=>{if(contextEnabled&&live())this.toggle('context')},!contextEnabled);at.setAttribute('aria-expanded',String(contextEnabled&&this.panel==='context'));contextDrop.append(at);
    if(contextEnabled&&this.panel==='context'){const menu=el('div','popup');menu.setAttribute('role','menu');for(const choice of s.contextChoices!){const option=button(choice.label,'ghost',()=>{if(!live())return;this.panel=undefined;this.intent({kind:'add_context',id:choice.id});this.render()});option.setAttribute('role','menuitem');menu.append(option)}contextDrop.append(menu)}actions.append(contextDrop);
    actions.append(this.iconButton('add','添加附件',()=>{if(live()&&s.canAttach)this.intent({kind:'pick_attachment'})},!enabled||!s.canAttach));
    // Exactly one local-only capability display immediately after @/+. No
    // host intent, permission edit, enable switch, or synthetic resource.
    const capabilityWrap=el('div','dropdown up composer-capabilities-trigger');
    const capability=this.iconButton('grid',s.locale==='en-US'?'Capabilities':'能力',()=>{if(currentView())this.toggle('capabilities')});
    capability.className+=' composer-capability-button';capability.setAttribute('aria-expanded',String(this.panel==='capabilities'));
    capabilityWrap.append(capability);if(this.panel==='capabilities')capabilityWrap.append(this.composerCapabilityCard(s.locale));actions.append(capabilityWrap);
    const hint=el('span','composer-hint',owner?owner.statusHint:!enabled?'只读':s.canSend?'Ctrl+Enter 发送':'');actions.append(hint,el('span','spacer'));
    const nativeOp=()=>owner&&live()?owner.operation(input.value):undefined;
    let nativeSubmitted=!!owner&&this.nativeComposerSubmitted===owner.identity;
    let composing=false;input.addEventListener?.('compositionstart',()=>{composing=true});input.addEventListener?.('compositionend',()=>{composing=false});
    const submit=(when?:'next_turn'|'after_completion')=>{if(composing)return;const text=input.value;
      if(owner){if(when||nativeSubmitted||!live())return;const op=nativeOp();if(!op)return;nativeSubmitted=true;this.nativeComposerSubmitted=owner.identity;this.popupBinding?.close();this.panel=undefined;
        owner.onDraft(op==='newtask'?'/newtask':text);owner.onIntent(op,op==='send'?text:undefined);send.disabled=true;return}
      if(!live()||!text.trim()||this.pendingSubmissions.has(key)||(!when&&!s.canSend)||(when&&!s.queueModes.includes(when)))return;
      this.drafts.set(key,text);this.popupBinding?.close();this.panel=undefined;
      this.intent({kind:'submit',text,...(when?{when}:{})},requestId=>this.pendingSubmissions.set(key,{requestId,text}));send.disabled=!s.canStop;if(queueWrap)queueWrap.hidden=true;
    };
    let queueWrap:HTMLDivElement|undefined;
    if(enabled&&s.queueModes.length){
      queueWrap=el('div','dropdown up');queueWrap.hidden=!input.value.trim()||this.pendingSubmissions.has(key);
      const q=this.iconButton('list','排队',()=>{if(live())this.toggle('queue')});q.setAttribute('aria-expanded',String(this.panel==='queue'));queueWrap.append(q);
      if(this.panel==='queue'){const menu=el('div','popup align-right');menu.setAttribute('role','menu');for(const mode of s.queueModes){const item=button(mode==='next_turn'?'下一轮发送':'完成后发送','ghost',()=>submit(mode));item.setAttribute('role','menuitem');menu.append(item)}queueWrap.append(menu)}actions.append(queueWrap);
    }
    if(enabled&&s.canVoice&&s.voiceActive)actions.append(el('span','voice-status recording','录音中'));
    actions.append(this.iconButton(s.voiceActive&&enabled?'stop':'mic',s.voiceActive&&enabled?'停止录音':'语音输入',()=>{if(live()&&s.canVoice)this.intent({kind:'voice_input'})},!enabled||!s.canVoice));
    const canStop=enabled&&s.canStop;
    const send=this.iconButton(canStop?'stop':'send',canStop?'暂停':'发送',()=>{if(live()){if(canStop){if(owner){if(!nativeSubmitted){nativeSubmitted=true;this.nativeComposerSubmitted=owner.identity;send.disabled=true;owner.onIntent('stop')}}else this.intent({kind:'stop'})}else submit()}},!enabled||(!canStop&&(!s.canSend||!input.value.trim()||this.pendingSubmissions.has(key))));actions.append(send);
    const updateNative=()=>{
      if(!owner)return;const op=nativeOp(),reserved=isReservedNewTaskCommand(input.value),invalid=reserved&&(!!owner.desktop||!isNewTaskCommand(input.value)),zh=s.locale!=='en-US';
      hint.textContent=invalid?(owner.desktop?(zh?'当前操作不可用':'Action unavailable'):(zh?'/newtask 不接受参数':'/newtask takes no arguments')):reserved&&!op&&!owner.busy?(zh?'当前任务不能创建后继任务':'This task cannot be replaced'):owner.statusHint;
      hint.title=hint.textContent??'';input.setAttribute('aria-invalid',String(invalid));send.disabled=nativeSubmitted||!live()||!canStop&&!op;
      send.title=canStop?(zh?'暂停':'Stop'):op==='newtask'?(zh?'新任务':'New task'):(zh?'发送':'Send');send.setAttribute('aria-label',send.title);
    };updateNative();
    input.oninput=()=>{if(owner){if(owner.isCurrent()&&!input.readOnly){owner.onDraft(input.value);resize();updateNative()}return}if(!live())return;this.drafts.set(key,input.value);resize();send.disabled=canStop?false:(!s.canSend||!input.value.trim()||this.pendingSubmissions.has(key));if(queueWrap)queueWrap.hidden=!input.value.trim()||this.pendingSubmissions.has(key);
      if(contextEnabled&&input.value.endsWith('@')&&this.panel!=='context'){this.panel='context';this.render()}
    };
    input.onkeydown=e=>{if(!composing&&!e.isComposing&&e.keyCode!==229&&(e.ctrlKey||e.metaKey)&&e.key==='Enter'&&live()&&(owner?!!nativeOp():s.canSend)){e.preventDefault();submit()}};
    comp.append(input,actions);shell.append(comp);
    const bar=el('div','composer-toolbar'),left=el('div','toolbar-left');
    const stat=enabled?s.stats:undefined;
    left.append(this.choiceControl('agent',enabled?s.agents:undefined,'agent','Agent',live,'',owner),this.choiceControl('model',enabled?s.models:undefined,'document','模型',live,this.modelHover(stat,s.locale)),this.choiceControl('thinking',enabled?s.thinking:undefined,'research','思考',live));bar.append(left);
    const summary=composerStatistics(stat,s.progress?.execution,this.coordinatorHistory,s.locale);
    const info=el('span','toolbar-stats',summary.text);info.title=summary.text+'；'+summary.detail;info.setAttribute('aria-description',summary.detail);bar.append(info);
    const right=el('div','toolbar-right');
    const quota=stat?.quotaRemainingPercent;
    right.append(this.miniUsage('quota',quota!==undefined&&quota<=100?Math.round(quota)+'%':undefined,'clock','剩余额度','—%'));
    right.append(this.miniUsage('balance',stat?.balance?formatBalance(stat.balance.amount,stat.balance.currency):undefined,'document','余额','—'));
    // Unknown usage is still a useful local presentation. No provider
    // controls or cache-warning receipt exist in this WebView contract.
    const usage=button('','meta-control ring-button',()=>{if(currentView())this.toggle('usage')});
    const zh=s.locale!=='en-US';usage.title=stat?.context?(zh?'上下文和统计':'Context and statistics'):(zh?'上下文：未报告':'Context: not reported');
    usage.setAttribute('aria-label',usage.title);usage.setAttribute('aria-expanded',String(this.panel==='usage'));
    usage.append(stat?.context?this.ring(stat.context.used,stat.context.size,false):el('span','context-unknown'));
    const usageWrap=el('div','dropdown up');usageWrap.append(usage);if(this.panel==='usage')usageWrap.append(this.usagePanel(stat,s.locale));right.append(usageWrap);bar.append(right);
    shell.append(bar);requestAnimationFrame(resize);return shell;
  }
  private closeStatistics(restoreFocus:boolean){
    const d=this.statsDialog;if(!d)return;
    this.releaseStatsAnchor?.();this.releaseStatsAnchor=undefined;
    this.statsDialog=undefined;if(d.open)d.close();d.remove();
    const trigger=this.root.querySelector<HTMLButtonElement>('.task-header-stat-button');
    trigger?.setAttribute('aria-expanded','false');if(restoreFocus)trigger?.focus({preventScroll:true});
  }
  /** Preserve the top-layer dialog and its controls across background RPC updates.
   * Removing and reinserting a dialog would silently release native modality. */
  private replaceView(content:HTMLElement){
    this.popupBinding?.dispose();this.popupBinding=undefined;
    const d=this.statsDialog;
    if(!d?.open||d.parentElement!==this.root){this.releaseStatsAnchor?.();this.releaseStatsAnchor=undefined;this.statsDialog=undefined;this.root.replaceChildren(content);this.bindPopup();return}
    for(const n of Array.from(this.root.children))if(n!==d)n.remove();
    this.root.insertBefore(content,d);this.bindPopup();
    this.releaseStatsAnchor?.();this.releaseStatsAnchor=anchorApiStatistics(d,content.querySelector('.conversation-pane'));
    const h=this.coordinator?this.coordinatorHistory:this.taskHistory;
    d.updateHistory(h?.availability==='available'?h.turns:[],h?.hasMore)
  }
  // The native archive owner has titles/checklist rows but no portable
  // TaskReference identity or typed provider history metrics. Its extra
  // explicit owner operations stay separate from ordinary ResearchHost.
  renderNativeOwnerHeader(view:NativeResearchView,actions:NativeOwnerHeaderActions,rerender:()=>void):{head:HTMLElement;progress?:HTMLElement}{
    if(this.snapshot||this.coordinator)throw Error('Owner chrome cannot replace a research snapshot');
    this.nativeChromeRender=rerender;
    const data:HeaderChromeSnapshot={taskTitle:view.title,role:view.role,locale:view.locale,todos:view.todos??[]};
    const {head}=this.taskHeader(data,undefined,view.summary,undefined,actions);
    return {head,...(this.overlay==='progress'&&data.todos.length?{progress:this.todoOverlay(data)}:{})};
  }
  private taskHeader(s:HeaderChromeSnapshot,exactCounts?:ProgressCounts,recordedSummary?:string,main?:CoordinatorSnapshot,owner?:NativeOwnerHeaderActions){
    const head=el('div','task-head');
    const toolbar=el('div','task-header-tools');toolbar.setAttribute('role','toolbar');toolbar.setAttribute('aria-label','任务操作');
    const collapse=this.iconButton(this.headerExpanded?'chevron-down':'chevron-right',this.headerExpanded?'折叠摘要':'展开摘要',()=>{this.headerExpanded=!this.headerExpanded;this.render()});collapse.setAttribute('aria-expanded',String(this.headerExpanded));
    const reference=!owner&&s.projectId&&s.taskId?taskReference({...s,projectId:s.projectId,taskId:s.taskId},main):undefined,clipboard=head.ownerDocument.defaultView?.navigator.clipboard;
    const copy=this.iconButton('copy',reference&&clipboard?'复制任务引用':'复制任务引用（无可用范围或剪贴板）',()=>{if(reference&&clipboard)void copyTaskReference(reference,clipboard).then(()=>notifyCopy('已复制任务引用'),()=>notifyCopy('复制失败：剪贴板不可用'))},!reference||!clipboard);
    const feedback=el('span','task-header-feedback');feedback.setAttribute('role','status');feedback.hidden=true;
    const notifyCopy=(message:string)=>{feedback.textContent=message;feedback.hidden=false;setTimeout(()=>{feedback.hidden=true},2200)};
    // The current host has neither a successful compaction/reassembly
    // capability nor a reviewed task invalidation/delete route. These icons
    // retain the intended toolbar geometry but never emit a write intent.
    const reassemble=owner?this.iconButton('refresh',s.locale==='en-US'?'Refresh':'刷新',()=>{if(owner.isCurrent()&&owner.canRefresh)owner.refresh()},!owner.canRefresh):this.iconButton('refresh','压缩后可重组提示词（当前主机未提供此能力）',()=>{},true);
    const remove=this.iconButton('trash','删除任务（当前主机未提供审查操作）',()=>{},true);
    toolbar.append(collapse,copy,reassemble,remove,...(owner?.additional??[]),el('span','spacer'));
    const history=main?this.coordinatorHistory:this.taskHistory,observed=taskHeaderMetrics(s,history),compact=compactHeaderUsage(s,history);
    const stat=button('','task-header-stat-button',()=>{if(owner||this.statsDialog?.open)return;
      const dialog=createApiStatisticsPanel({turns:history?.availability==='available'?history.turns:[],hasMore:history?.hasMore,onClose:()=>this.closeStatistics(true)});
      this.statsDialog=dialog;this.root.append(dialog);dialog.showModal();this.releaseStatsAnchor=anchorApiStatistics(dialog,this.root.querySelector('.conversation-pane'));stat.setAttribute('aria-expanded','true')});
    stat.title=compact.join('  ')+(observed.coverage?' · '+observed.coverage:'')+(compact[4]!=='TPM:—'?' · TPM = 已报告轮次输入及输出 Token / 关联实际历时（分钟）':'')+' · 金额未报告；账户余额不计入任务消费';stat.setAttribute('aria-label','查看 API 速率历史');stat.setAttribute('aria-expanded',String(!!this.statsDialog?.open));stat.setAttribute('aria-haspopup','dialog');stat.append(this.glyph('chart'),el('span','task-header-usage',compact.join('  ')));
    stat.disabled=!!owner;toolbar.append(stat);head.append(toolbar,feedback);
    const title=el('div','task-title');const role=s.progress?.actualAgent?.role??s.role??s.progress?.assignedRole?.role;if(role){const g=this.glyph('agent-'+role);g.title=roleNames[role]+(!s.progress?.actualAgent?.role&&!s.role&&s.progress?.assignedRole?'（已分派）':'');title.append(g)}
    const display=taskDisplayTitle(s.taskTitle,s.progress?.permanentTitle);const titleText=el('span','task-title-text',display);if(display!==s.taskTitle){title.dataset.authored='原始任务：'+s.taskTitle;titleText.setAttribute('aria-description','原始任务：'+s.taskTitle)}title.append(titleText);const graphLabel=graphRevisionLabel(s.progress?.graphPin,s.progress?.actualAgent?.graphRevision,s.progress?.projectGeneration??'');if(graphLabel)title.append(el('span','task-graph-revision',graphLabel));head.append(title);
    const overview=recordedSummary??s.progress?.committedSummary?.overview??s.summary?.overview;if(this.headerExpanded&&overview){const chars=Array.from(overview),summary=el('div','summary-overview',chars.length>128?chars.slice(0,127).join('')+'…':overview);if(chars.length>128)summary.title=overview;head.append(summary);}
    const disclosureState=deriveTodoDisclosure(s,exactCounts),counts=disclosureState.counts;
    if(disclosureState.visible){
      const completed=disclosureState.complete;
      const disclosure=el('div','task-progress-disclosure');const todo=button('','task-progress-trigger',()=>this.switchOverlay('progress'));todo.setAttribute('aria-expanded',String(this.overlay==='progress'));todo.setAttribute('aria-label','研究进度');todo.append(this.glyph('list'),el('span','task-progress-count'+(completed?' complete':''),counts.done+'/'+counts.total),el('span','task-progress-current'+(completed?' complete':''),disclosureState.currentTitle??''),el('span','spacer'));
      if(s.progress?.effectiveWork?.measuredMs!==undefined)todo.append(el('span','task-progress-duration',this.workText(s.progress.effectiveWork)));
      todo.append(this.glyph('chevron-down'));disclosure.append(todo);const edge=this.progressEdge(counts);if(edge&&this.overlay!=='progress')disclosure.append(edge);head.append(disclosure)
    }return {head,counts};
  }
  private mountRecordedHistory(pane:HTMLElement,conversation:HTMLElement,history:CoordinatorHistorySnapshot|TaskHistorySnapshot,child:boolean){
    const completion=child&&'completion'in history?history.completion:undefined;
    const rows=this.handoffs?.rows??[];let next=0;
    const handoffsBefore=(ms:number)=>{while(next<rows.length&&rows[next]!.createdMs<=ms)conversation.append(this.handoffCard(rows[next++]!))};
    const label=recordedHistoryAvailabilityLabel(history.availability);if(label){conversation.append(el('div','history-availability',label));if(completion)conversation.append(renderApiCard('complete',completion.report,undefined,completion).card);this.handoffRows(conversation);return}
    if(history.availability==='available'){
      let completionRendered=false;const rail=el('div','coordinator-history-rail');rail.setAttribute('aria-label','执行轨迹');
      for(const turn of history.turns){
        handoffsBefore(turn.startedMs??0);
        const instruction=child;const human=el('article',instruction?'message agent task-instruction':'message human');human.dataset.historyTurn=String(turn.index);const humanBody=el('div','message-body');if(instruction){human.classList.add(turn.userText.length<=30?'preset-small':turn.userText.length<=100?'preset-medium':'preset-large');humanBody.append(el('div','task-instruction-caption','任务指令'))}humanBody.append(el('div','message-text',turn.userText));human.append(humanBody);conversation.append(human);
        if(turn.assistantText!==undefined){if(completion?.duplicateTurnIndex===turn.index&&turn.assistantText===completion.report&&!turn.sourceTruncated){conversation.append(renderApiCard('complete',completion.report,turn,completion).card);completionRendered=true}else conversation.append(renderApiCard('assistant',turn.assistantText,turn).card)}
        const m=turn.metrics,parts=[turn.profileName,turn.model,fullTime(turn.startedMs),turn.endedMs===undefined?undefined:'结束 '+fullTime(turn.endedMs),turn.endedMs===undefined?undefined:'历时 '+duration(turn.endedMs-turn.startedMs),m?.inputTotal===undefined?(m?.read===undefined?undefined:'读取 '+formatTokens(m.read)):'输入 '+formatTokens(m.inputTotal),m?.write===undefined?undefined:'输出 '+formatTokens(m.write),m?.cacheHitPercent===undefined?undefined:'缓存 '+m.cacheHitPercent.toFixed(2)+'%',m?.rpm===undefined?undefined:'RPM '+formatTokens(m.rpm),m?.observedModelCalls===undefined?undefined:'实际模型调用 '+m.observedModelCalls,turn.sourceTruncated?'原记录已截断':undefined].filter(Boolean);
        const mark=button('','history-turn-mark',()=>human.scrollIntoView({block:'start',behavior:window.matchMedia('(prefers-reduced-motion: reduce)').matches?'instant':'smooth'}));mark.setAttribute('aria-label',parts.join(' · '));mark.append(el('span','history-turn-dash'),el('span','history-turn-tip',parts.join(' · ')));rail.append(mark);
      }
      if(history.turns.length){pane.classList.add('has-history-rail');pane.append(rail)}if(history.hasMore)conversation.append(el('small','projection-more','仅显示已完整读取的历史记录'));
      if(completion&&!completionRendered)conversation.append(renderApiCard('complete',completion.report,undefined,completion).card);
      handoffsBefore(Infinity);if(this.handoffs?.hasMore)conversation.append(el('small','projection-more','仅显示已完整读取的交接记录'));
    }
  }
  private coordinatorRender(c:CoordinatorSnapshot){
    const main=c.main;if(!main)return;
    const scope='main/'+c.projectId+'/'+c.generation+'/'+main.conversationId,oldInput=this.root.querySelector('textarea'),popupFocused=this.popupHadFocus(scope),focused=this.renderedComposerScope===scope&&oldInput!==null&&document.activeElement===oldInput,selection=focused?[oldInput.selectionStart,oldInput.selectionEnd,oldInput.selectionDirection] as const:undefined,oldScroll=this.root.querySelector('.conversation'),bottom=!oldScroll||oldScroll.scrollHeight-oldScroll.scrollTop-oldScroll.clientHeight<64;
    const v=el('div','mock-chat research-view');const title=main.title??main.name;
    const presentation:Omit<ResearchSnapshot,'status'>={projectId:c.projectId,taskId:main.conversationId,revision:c.viewRevision,taskTitle:title,role:'coordinator',todos:main.todos,messages:[],attachments:[],queueModes:[],queue:[],canSend:false,canStop:false,canAttach:false};
    // The scope is a recorded main conversation, not a child TaskState.
    // No child status, fake historical message, provider or action is issued.
    const {head}=this.taskHeader(presentation,main.todoCounts,main.summary,c);v.append(head);
    const tabs=el('div','research-work-tabs');tabs.setAttribute('role','tablist');for(const [key,label] of [['work','工作'],['activity','活动']] as const){const tab=button(label,'research-work-tab',()=>{this.activeTab=key;this.overlay=undefined;this.closeStatistics(false);this.render()});tab.setAttribute('role','tab');tab.setAttribute('aria-selected',String(this.activeTab===key));tabs.append(tab)}v.append(tabs);
    const pane=el('div','conversation-pane'),conversation=el('div','conversation');conversation.setAttribute('role','log');
    if(this.activeTab==='activity'){const entry=el('section','recorded-progress');const phase={reserved:'已保留',active:'已记录活动',closed:'已关闭',interrupted:'已中断'}[main.phase];entry.append(el('span','projection-label',phase));if(main.todos.length)entry.append(this.todoOverlay(presentation,true,main.todoCounts));conversation.append(entry)}
    if(this.activeTab==='work'){if(this.coordinatorHistory)this.mountRecordedHistory(pane,conversation,this.coordinatorHistory,false);else this.handoffRows(conversation)}
    pane.prepend(conversation);if(this.overlay==='progress'&&main.todos.length)pane.append(this.todoOverlay(presentation,false,main.todoCounts));v.append(pane,this.mainComposer(presentation));this.replaceView(v);this.renderedComposerScope=scope;if(selection){const input=v.querySelector('textarea');input?.focus({preventScroll:true});input?.setSelectionRange(...selection)}else this.restorePopupFocus(popupFocused);requestAnimationFrame(()=>{if(v.isConnected&&this.coordinator===c)conversation.scrollTop=bottom?conversation.scrollHeight:oldScroll?.scrollTop??0});
  }
  private render(){
    if(this.nativeChromeRender){this.nativeChromeRender();return}this.cardDetails?.close();if(this.coordinator){this.coordinatorRender(this.coordinator);return}
    const s=this.snapshot;if(!s)return;
    const scope='task/'+s.projectId+'/'+(s.progress?.projectGeneration??'')+'/'+s.taskId,oldInput=this.root.querySelector('textarea'),popupFocused=this.popupHadFocus(scope);const wasFocused=this.renderedComposerScope===scope&&oldInput!==null&&document.activeElement===oldInput;
    const selection=wasFocused?[oldInput.selectionStart,oldInput.selectionEnd,oldInput.selectionDirection] as const:undefined;const oldScroll=this.root.querySelector('.conversation');const bottom=!oldScroll||oldScroll.scrollHeight-oldScroll.scrollTop-oldScroll.clientHeight<64;
    const view=el('div','mock-chat research-view');const {head,counts}=this.taskHeader(s);view.append(head);
    if(s.progress){const tabs=el('div','research-work-tabs');tabs.setAttribute('role','tablist');for(const [key,label] of [['work','工作'],['activity','活动']] as const){const tab=button(label,'research-work-tab',()=>{this.activeTab=key;this.overlay=undefined;this.closeStatistics(false);this.render()});tab.setAttribute('role','tab');tab.setAttribute('aria-selected',String(this.activeTab===key));tabs.append(tab)}view.append(tabs)}
    const pane=el('div','conversation-pane');
    const conversation=el('div','conversation');conversation.setAttribute('role','log');
    if(this.activeTab==='activity'&&s.progress)conversation.append(this.progressView(s));else for(const m of s.messages){
      let bubble:HTMLElement,body:HTMLElement;
      if(m.kind==='user'||m.kind==='coordinator_input'){
        bubble=el('article',messagePresentation(m.kind));bubble.dataset.kind=m.kind;body=el('div','message-body');body.append(el('div','message-text',m.text));bubble.append(body);
      }else{
        const api=renderApiCard(m.kind,m.text);bubble=api.card;body=api.body;
      }
      if(m.file&&isWorkspaceFileRef(m.file)&&!m.artifacts?.some(a=>a.file.relativePath===m.file!.relativePath&&a.file.workspaceId===m.file!.workspaceId&&a.file.generation===m.file!.generation)){const path=el('span','artifact-legacy',m.file.relativePath);path.title=m.file.relativePath;body.append(path)}for(const artifact of m.artifacts??[])body.append(this.artifactRow(s,artifact));conversation.append(bubble)}
    if(this.activeTab==='work'){const artifacts=this.artifacts(s);if(artifacts)conversation.append(artifacts);const permission=this.permissionCard(s);if(permission)conversation.append(permission)}
    if(this.activeTab==='work'){if(this.taskHistory)this.mountRecordedHistory(pane,conversation,this.taskHistory,true);else this.handoffRows(conversation)}pane.prepend(conversation);if(this.overlay==='progress'&&(s.todos.length||counts.total>0))pane.append(this.todoOverlay(s));view.append(pane);
    if(s.queue.length){const queue=el('div','queuepanel');for(const q of s.queue){const row=el('div','queue-row');row.append(el('small','',q.when==='next_turn'?'下一轮':'完成后'),el('span','queued-text',q.text),this.iconButton('close','移除排队',()=>this.intent({kind:'remove_queue',entryId:q.id})));queue.append(row)}view.append(queue)}
    view.append(this.mainComposer(s));if(this.documentPanel?.available){const workspace=el('div','research-with-artifact-panel');workspace.append(view,this.documentPanel.element);this.replaceView(workspace)}else this.replaceView(view);this.renderedComposerScope=scope;if(selection){const input=view.querySelector('textarea');input?.focus({preventScroll:true});input?.setSelectionRange(...selection)}else this.restorePopupFocus(popupFocused);requestAnimationFrame(()=>{if(view.isConnected&&this.snapshot===s)conversation.scrollTop=bottom?conversation.scrollHeight:oldScroll?.scrollTop??0})
  }
}
