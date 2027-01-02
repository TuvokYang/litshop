import {Injectable,computed,signal} from '@angular/core';
import {decodeHostMessage,taskDisplayTitle,type GraphControlSummary,type ResearchSnapshot,type ProgressTaskRow,type Role} from '../../../../src/contracts.js';
import {decodeCoordinatorSnapshot,type CoordinatorSnapshot} from '../../../../src/coordinator-presentation.js';
import {decodeBoardEventBatch,type BoardEventBatch,type BoardSignal} from '../../../../src/board-event-journal.js';
import {graphRevisionLabel} from '../../../../src/graph-record-labels.js';
type Locale='zh-CN'|'en-US';
export type GraphRecordsTab='scope'|'proposals'|'pins'|'relations';
interface ExactBoard {readonly epoch:number;readonly projectId:string;readonly generation:string;readonly revision:number;readonly locale:Locale}
interface RecordsSource{readonly exact:ExactBoard;readonly scope:GraphControlSummary;readonly tasks:readonly ProgressTaskRow[];readonly partial:boolean;readonly coordinator?:CoordinatorSnapshot}
interface Observations{readonly byId:ReadonlyMap<string,BoardSignal>;readonly cursor:string|null;readonly partial:boolean;readonly reported:boolean}
const emptyObservations:Observations={byId:new Map(),cursor:null,partial:false,reported:false};
const roleNames:Record<Role,readonly [string,string]>={coordinator:['协调器','Coordinator'],executor:['执行器','Executor'],verifier:['验证器','Verifier'],reviewer:['审查器','Reviewer'],writer:['写作','Writer'],researcher:['研究器','Researcher']};
const t=(l:Locale,zh:string,en:string)=>l==='en-US'?en:zh;
const name=(r:ProgressTaskRow)=>taskDisplayTitle(r.title,r.permanentTitle);
const p=(label:string,value:string|number)=>({label,value:String(value)});
const same=(a:ExactBoard,b:ExactBoard)=>a.projectId===b.projectId&&a.generation===b.generation&&a.revision===b.revision&&a.locale===b.locale;
const validRole=(r:Role,l:Locale)=>roleNames[r][l==='en-US'?1:0];
function revisionLabel(row:ProgressTaskRow,generation:string,l:Locale){
 if(l==='zh-CN')return graphRevisionLabel(row.graphPin,row.actualAgent?.graphRevision,generation);
 const labels:string[]=[];
 if(row.graphPin)labels.push((row.graphPin.projectGeneration===generation?'Pinned':'Prior generation pin')+' v'+row.graphPin.graphRevision);
 if(row.actualAgent?.graphRevision)labels.push('Actual v'+row.actualAgent.graphRevision);
 return labels.join(' / ');
}
function signalFingerprint(r:BoardSignal):string{return JSON.stringify([r.sequence,r.generation,r.timeMs,r.sourceTaskId,r.sourceTaskRevision,r.sourceAttemptId,r.targetTaskId,r.targetTaskRevision,r.receiveAttemptId??null,r.summary,r.route]);}
/** Read-only projection. Saved authorizations are historical records, not
 * today's live capability; signal receipts never assert a currently configured
 * port link. All identity witnesses remain internal keys, not display text. */
export function projectGraphRecords(source:RecordsSource,observations:Observations){
 const {exact,scope,tasks,partial,coordinator}=source,l=exact.locale,g=exact.generation;
 const grant=scope.savedGrant?(scope.savedGeneration===g?t(l,'已保存 · 实时授权仅宿主可确认','Saved · active authorization confirmed only by host'):t(l,'旧代记录','Prior generation record')):scope.savedRevision?t(l,'已撤销','Revoked'):t(l,'无记录','No record');
 const scopeRows=[p(t(l,'授权记录','Authorization record'),grant)];
 if(scope.savedRevision)scopeRows.push(p(t(l,'记录版本','Record revision'),'v'+scope.savedRevision));
 if(scope.savedGrant)scopeRows.push(p(t(l,'范围','Scope'),[scope.topology?t(l,'拓扑','Topology'):undefined,scope.taskRules?t(l,'任务规则','Task rules'):undefined,scope.roleTemplate?t(l,'角色提示','Role prompt'):undefined].filter(Boolean).join('、')),
   p(t(l,'角色','Roles'),scope.childRoles.map(r=>validRole(r,l)).join('、')),p(t(l,'固定任务上限','Maximum pinned tasks'),scope.maxPins!));
 const proposals=scope.pendingProposals.map(r=>({key:r.sequence,rows:[p(t(l,'来源轮次','Source turn'),r.sourceTurn),p(t(l,'基础版本','Base revision'),'v'+r.baseRevision),p(t(l,'变更 / 固定任务','Changes / pins'),r.editCount+' / '+r.pinCount)]}));
 const pins=tasks.flatMap(task=>{const label=revisionLabel(task,g,l);return label?[{key:task.id,title:name(task),label}]:[]});
 const byId=new Map(tasks.map(row=>[row.id,row]));
 let relationPartial=partial;
 const dependencies=tasks.flatMap(row=>{
   const dep=Array.from(new Set(row.dependencies??[])).filter(i=>i!==row.id);
   const blockers=Array.from(new Set(row.blockedBy??[])).filter(i=>i!==row.id);
   const resolved=dep.flatMap(i=>byId.has(i)?[name(byId.get(i)!)]:[]),waiting=blockers.flatMap(i=>byId.has(i)?[name(byId.get(i)!)]:[]);
   const unresolved=dep.length-resolved.length,unloaded=blockers.length-waiting.length;
   if(unresolved||unloaded||row.dependencies?.includes(row.id)||row.blockedBy?.includes(row.id))relationPartial=true;
   return dep.length||blockers.length?[{key:row.id,title:name(row),dependencies:resolved,blockedBy:waiting,unresolved:unresolved?t(l,'未加载依赖 ','Unloaded dependencies ')+unresolved:undefined,
     unloaded:unloaded?t(l,'未加载阻塞项 ','Unloaded blockers ')+unloaded:undefined}]:[];
 });
 const delegates=coordinator?.main?.delegations.flatMap(d=>{
  const task=byId.get(d.childTaskId);if(!task){relationPartial=true;return [];}
  return [{key:d.sequence,source:coordinator!.main!.title??coordinator!.main!.name,target:name(task),role:validRole(d.targetRole,l)}];
 })??[];
 if(coordinator?.main?.hasMoreDelegations)relationPartial=true;
 const signals=[...observations.byId.values()].sort((a,b)=>BigInt(a.sequence)<BigInt(b.sequence)?-1:BigInt(a.sequence)>BigInt(b.sequence)?1:0).map(r=>{
  const src=byId.get(r.sourceTaskId),dst=byId.get(r.targetTaskId);
  // Do not attach an earlier physical attempt to the current task card.
  const sourceExact=src?.lastAttemptId===r.sourceAttemptId&&!!src.taskRevision&&BigInt(src.taskRevision)>=BigInt(r.sourceTaskRevision);
  const targetExact=!!dst&&(dst.taskRevision===r.targetTaskRevision&&!dst.lastAttemptId||!!r.receiveAttemptId&&dst.lastAttemptId===r.receiveAttemptId&&!!dst.taskRevision&&BigInt(dst.taskRevision)>=BigInt(r.targetTaskRevision));
  return {key:r.eventId,source:sourceExact?name(src!):t(l,'历史发送任务','Historical sender'),target:targetExact?name(dst!):t(l,'历史接收任务','Historical recipient'),
   route:r.route.outputPort+' → '+r.route.inputSlot,revision:'v'+r.route.graphRevision,turn:t(l,'来源轮次 ','Source turn ')+r.route.sourceTurn,time:new Intl.DateTimeFormat(l,{dateStyle:'short',timeStyle:'medium'}).format(r.timeMs)};
 });
 return {scopeRows,proposals,pins,dependencies,delegates,signals,partial,relationPartial,signalsPartial:observations.partial,signalsReported:observations.reported};
}

@Injectable()
export class GraphRecordsStore{
 private readonly source=signal<RecordsSource|null>(null);
 private readonly observations=signal<Observations>(emptyObservations);
 private readonly openState=signal(false);
 private readonly tab=signal<GraphRecordsTab>('scope');
 private epoch=0;
 readonly view=computed(()=>{
  const s=this.source(),l=s?.exact.locale??'zh-CN',data=s?projectGraphRecords(s,this.observations()):null;
  return {exact:s?.exact??null,visible:!!s,open:this.openState(),tab:this.tab(),data,
   title:t(l,'研究图记录','Research graph records'),close:t(l,'关闭','Close'),tabs:[{key:'scope' as const,label:t(l,'范围','Scope')},{key:'proposals' as const,label:t(l,'待审提案','Pending proposals')},{key:'pins' as const,label:t(l,'固定版本','Pinned versions')},{key:'relations' as const,label:t(l,'依赖与信号','Dependencies and signals')}],
   noProposals:t(l,'无待审提案','No pending proposals'),proposalNote:t(l,'详细变更及审核请在宿主中查看。','Inspect detailed edits and reviews in the host.'),
   noPins:t(l,'无固定版本记录','No pinned version records'),partial:t(l,'当前仅展示已加载任务','Only loaded tasks shown'),
   dependency:t(l,'任务依赖','Task dependencies'),blocked:t(l,'等待','Waiting for'),delegation:t(l,'协调委派','Coordinator delegation'),
   noDependencies:t(l,'未报告依赖或委派记录','No reported dependencies or delegations'),
   signalTitle:t(l,'已记录的端口通信','Recorded port communication'),signalNote:t(l,'通信记录不代表当前图的连接配置。完整端口配置请在宿主中查看。','Communication receipts are not the current graph configuration. Inspect full port declarations and links in the host.'),
   noSignals:data?.signalsReported?t(l,'已加载记录中无端口通信','No port communication in loaded records'):t(l,'尚未收到端口通信记录','No port communication records received'),
   signalPartial:t(l,'仅显示已加载的通信记录','Only loaded communication records shown')};
 });
 /** Receives a project view already selected by the typed owner. It is
  * checked again against the existing real read-only DTO decoder. */
 bindSnapshot(raw:ResearchSnapshot|null,rawCoordinator?:CoordinatorSnapshot|null):boolean{
  if(raw===null){this.clear();return true;}
  let s:ResearchSnapshot;try{const decoded=decodeHostMessage({version:1,type:'research.snapshot',snapshot:structuredClone(raw)});if(!decoded||decoded.type!=='research.snapshot')return false;s=decoded.snapshot;}catch{return false;}
  const p=s.progress;
  if(p?.selection!=='project'||s.taskId!==s.projectId||!p.projectGeneration||!p.graphControl){this.clear();return true;}
  const exact:ExactBoard={epoch:this.epoch,projectId:s.projectId,generation:p.projectGeneration,revision:s.revision,locale:s.locale??'zh-CN'};
  const old=this.source();if(old?.exact.projectId===exact.projectId&&(BigInt(exact.generation)<BigInt(old.exact.generation)||exact.generation===old.exact.generation&&exact.revision<old.exact.revision))return false;
  let c:CoordinatorSnapshot|undefined;
  if(rawCoordinator){try{c=decodeCoordinatorSnapshot(structuredClone(rawCoordinator));}catch{return false;}if(!c||c.projectId!==exact.projectId||c.generation!==exact.generation||c.viewRevision!==exact.revision)return false;}
  const tasks=p.tasks??[];
  if(new Set(tasks.map(row=>row.id)).size!==tasks.length)return false;
  const next:RecordsSource={exact,scope:p.graphControl,tasks,partial:p.hasMoreTasks===true||p.taskCounts.total>tasks.length,coordinator:c};
  // Same exact view may re-deliver identical records and add an independently
  // valid coordinator projection. If facts change within that view, close
  // the read-only modal so its selected tab cannot display stale records.
  if(old&&same(old.exact,exact)){
   const fingerprint=(x:RecordsSource)=>JSON.stringify([x.scope,x.tasks,x.partial]);
   if(fingerprint(old)!==fingerprint(next))return false;
   if(JSON.stringify(old.coordinator)===JSON.stringify(next.coordinator))return true;
   this.openState.set(false);
  }else{this.clear();}
  this.source.set({...next,exact:{...exact,epoch:this.epoch}});return true;
 }
 clear():void{this.epoch++;this.openState.set(false);this.source.set(null);this.observations.set(emptyObservations);this.tab.set('scope');}
 private current(expected:ExactBoard|null):RecordsSource|null{const s=this.source();return s&&expected&&expected.epoch===s.exact.epoch&&same(expected,s.exact)?s:null;}
 open(expected:ExactBoard|null):boolean{const s=this.current(expected);if(!s)return false;this.tab.set(s.scope.pendingProposals.length?'proposals':'scope');this.openState.set(true);return true;}
 close():void{this.openState.set(false);}
 select(expected:ExactBoard|null,tab:GraphRecordsTab):boolean{if(!this.current(expected)||!this.openState()||!['scope','proposals','pins','relations'].includes(tab))return false;this.tab.set(tab);return true;}
 /** An explicit exact host journal page may add observed port routes. This
  * is optional; absence of a journal is never inferred as absence of links. */
 admitBoardEvents(raw:BoardEventBatch):boolean{
  let batch:BoardEventBatch|undefined;try{batch=decodeBoardEventBatch(structuredClone(raw));}catch{return false;}
  const s=this.source();if(!batch||!s||batch.projectId!==s.exact.projectId||batch.generation!==s.exact.generation||batch.revision!==s.exact.revision)return false;
  if(batch.signals===undefined)return true;
  const prior=this.observations(),cursor=prior.cursor;
  if(cursor!==null&&BigInt(batch.highWaterSequence)<BigInt(cursor))return false;
  if(cursor===batch.highWaterSequence&&!batch.historyGap&&batch.signals.every(event=>{const old=prior.byId.get(event.eventId);return !!old&&signalFingerprint(old)===signalFingerprint(event);}))return true;
  const rows=new Map(batch.historyGap?[]:prior.byId),incoming=batch.signals;
  for(const event of incoming){const existing=prior.byId.get(event.eventId);if(existing&&signalFingerprint(existing)!==signalFingerprint(event))return false;rows.set(event.eventId,event);}
  const sorted=[...rows.values()].sort((a,b)=>BigInt(a.sequence)<BigInt(b.sequence)?-1:1),trimmed=sorted.slice(-256);
  const partial=prior.partial||batch.historyGap||(!cursor&&batch.afterSequence!=='0')||!!cursor&&batch.afterSequence!==cursor||trimmed.length<sorted.length;
  this.observations.set({byId:new Map(trimmed.map(r=>[r.eventId,r])),cursor:batch.highWaterSequence,partial,reported:true});return true;
 }
}
