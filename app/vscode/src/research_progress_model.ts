// Presentation mapping for verified, bounded, read-only protobuf snapshots.
// No transcript text, active composer or fictional live metrics in this slice.
import {
  ResearchTaskStatus,ResearchTodoStatus,ResearchRole,ResearchWorkCoverage,ResearchTurnOutcome,ResearchTokenBasis,
  type ResearchProgressHeader,type ResearchProgressPage,type ResearchTaskProjection,type ResearchTodoProjection,type ResearchAttemptProjection,type ResearchSummary,type ResearchTaskTimes,type ResearchMeasuredWork,type ResearchRecordedTurn,type ResearchObservedExecution,type ResearchToolCounts,type ResearchAgentReceipt,
} from '../../../crates/litshop-rpc/proto/generated/ts/litshop/application/v1/application_pb';
import {observedExecution,type ObservedExecution,type ResearchSnapshot,type ProgressTaskRow,type TodoRow,type ProgressAttemptRow,type ProgressTimes,type EffectiveWork,type RecordedTurn,type ActualAgent,type ToolCounts,type TaskState,type Role,type Statistics} from '../../../ui/webview/src/contracts';
import type {ProgressSelectionInput,ApplicationClient} from './rpc';

const MAX_ROWS=256;
const number=(n?:bigint)=>n===undefined||n<0n||n>BigInt(Number.MAX_SAFE_INTEGER)?undefined:Number(n);
const millis=(n?:bigint)=>{const v=number(n);return v===undefined||v>8.64e15?undefined:v;};
const finite=(v?:number)=>v!==undefined&&Number.isFinite(v)&&v>=0?v:undefined;
function required(n:bigint,field:string){const v=number(n);if(v===undefined)throw Error('Research '+field+' exceeds supported display range');return v;}
const taskStatus=(status:ResearchTaskStatus):TaskState=>{
  switch(status){
    case ResearchTaskStatus.PENDING:return 'pending';case ResearchTaskStatus.CLAIMED:return 'claimed';case ResearchTaskStatus.RUNNING:return 'running';
    case ResearchTaskStatus.SUCCEEDED:return 'completed';case ResearchTaskStatus.FAILED:return 'failed';case ResearchTaskStatus.CANCELLED:return 'cancelled';
    case ResearchTaskStatus.INTERRUPTED:return 'interrupted';case ResearchTaskStatus.INVALIDATED:return 'invalidated';default:throw Error('Unknown research task status');
  }
};
const todoStatus=(status:ResearchTodoStatus):TodoRow['status']=>{
  switch(status){case ResearchTodoStatus.PENDING:return 'pending';case ResearchTodoStatus.RUNNING:return 'running';case ResearchTodoStatus.DONE:return 'done';case ResearchTodoStatus.INVALIDATED:return 'invalidated';default:throw Error('Unknown research TODO status');}
};
const actualRole=(r?:ResearchRole):Role|undefined=>{
  switch(r){case ResearchRole.COORDINATOR:return 'coordinator';case ResearchRole.EXECUTOR:return 'executor';case ResearchRole.VERIFIER:return 'verifier';case ResearchRole.WRITER:return 'writer';case ResearchRole.REVIEWER:return 'reviewer';default:return undefined;}
};
function actualAgent(a?:ResearchAgentReceipt):ActualAgent|undefined{
  return a?{name:a.profileName,role:actualRole(a.role?.role),roleName:a.role?.name}:undefined;
}
function times(t?:ResearchTaskTimes):ProgressTimes|undefined{
  return t?{createdMs:millis(t.createdMs),updatedMs:millis(t.updatedMs),attemptCount:number(t.attemptCount),claimedMs:millis(t.claimedMs),startedMs:millis(t.startedMs),endedMs:millis(t.endedMs),invalidatedMs:millis(t.invalidatedMs)}:undefined;
}
function work(w?:ResearchMeasuredWork):EffectiveWork|undefined{
  if(!w)return undefined;
  const intervals=number(w.observedIntervals),epochs=number(w.clockEpochs);
  if(intervals===undefined||epochs===undefined)return undefined;
  const coverage=w.coverage===ResearchWorkCoverage.PARTIAL?'partial':w.coverage===ResearchWorkCoverage.UNKNOWN?'unknown':undefined;
  if(!coverage)return undefined;
  return {coverage,measuredMs:coverage==='partial'?number(w.measuredMs):undefined,observedIntervals:intervals,clockEpochs:epochs,agentTimeUnknown:w.agentTimeUnknown};
}
function tools(t?:ResearchToolCounts):ToolCounts|undefined{
  if(!t)return undefined;
  const started=number(t.started),completed=number(t.completed),failed=number(t.failed),denied=number(t.denied),unresolved=number(t.unresolved);
  return started===undefined||completed===undefined||failed===undefined||denied===undefined||unresolved===undefined?undefined:{started,completed,failed,denied,unresolved};
}
function recorded(t?:ResearchRecordedTurn):RecordedTurn|undefined{
  if(!t?.statistics)return undefined;
  const turn=number(t.turn),startedMs=millis(t.startedMs),endedMs=millis(t.endedMs),elapsedMs=number(t.statistics.elapsedMs),observedModelCalls=number(t.statistics.observedModelCalls);
  if(turn===undefined||startedMs===undefined||endedMs===undefined||elapsedMs===undefined||observedModelCalls===undefined)return undefined;
  const outcome=({[ResearchTurnOutcome.COMPLETED]:'completed',[ResearchTurnOutcome.CANCELLED]:'cancelled',[ResearchTurnOutcome.FAILED]:'failed',[ResearchTurnOutcome.INTERRUPTED]:'interrupted'} as const)[t.outcome as 1|2|3|4];
  const tokenBasis=({[ResearchTokenBasis.PROVIDER_TURN]:'provider_turn',[ResearchTokenBasis.OBSERVED_MODEL_CALLS]:'observed_model_calls',[ResearchTokenBasis.LEGACY_RESPONSE_UNKNOWN_SCOPE]:'legacy_response_unknown_scope',[ResearchTokenBasis.UNREPORTED]:'unreported'} as const)[t.statistics.tokenBasis as 1|2|3|4];
  if(!outcome||!tokenBasis)return undefined;
  const v=t.statistics,st:Statistics={read:number(v.tokens?.read),write:number(v.tokens?.write),readCache:number(v.tokens?.readCache),writeCache:number(v.tokens?.writeCache),rounds:number(v.tools?.rounds),averageTps:finite(v.averageTps),peakTps:finite(v.maxTps),rpm:finite(v.rpm),cacheHitPercent:finite(v.cacheHitPercent)};
  return {attemptId:t.attemptId,turn,startedMs,endedMs,outcome,tokenBasis,observedModelCalls,elapsedMs,stats:Object.values(st).some(x=>x!==undefined)?st:undefined,inputTotal:number(v.tokens?.inputTotal),providerTools:tools(v.tools?.provider),nativeTools:tools(v.tools?.native),toolCountsTruncated:v.tools?.truncated};
}
function execution(r?:ResearchObservedExecution):ObservedExecution|undefined {
  if(!r)return undefined;
  const result={coverage:'observed_only' as const,
    startedAttempts:number(r.startedAttempts),recordedAttempts:number(r.recordedAttempts),
    archivedPhysicalStarts:number(r.archivedPhysicalStarts),linkedPhysicalTurns:number(r.linkedPhysicalTurns),
    providerTurns:number(r.providerTurns),observedCallTurns:number(r.observedCallTurns),unreportedTurns:number(r.unreportedTurns),
    read:number(r.tokens?.read),write:number(r.tokens?.write),readCache:number(r.tokens?.readCache),writeCache:number(r.tokens?.writeCache),inputTotal:number(r.tokens?.inputTotal),
    observedModelCalls:number(r.observedModelCalls),providerToolCalls:number(r.providerToolCalls),nativeToolCalls:number(r.nativeToolCalls),
    distinctObservedToolCalls:number(r.distinctObservedToolCalls),toolRounds:number(r.toolRounds),linkedWallMs:number(r.linkedWallMs),
    averageWallTps:finite(r.averageWallTps),peakReportedTps:finite(r.peakReportedTps),observedWallRpm:finite(r.observedWallRpm),cacheHitPercent:finite(r.cacheHitPercent)};
  return observedExecution(result)?result:undefined;
}
function count(c?:{done:number;total:number}){if(!c)throw Error('Research counts unavailable');return {done:c.done,total:c.total};}
function projectTask(row:ResearchTaskProjection):ProgressTaskRow{
  return {id:row.id,title:row.title,status:taskStatus(row.status),parentId:row.parentId,todoCounts:count(row.todoProgress),times:times(row.times),actualAgent:actualAgent(row.actualAttemptAgent),effectiveWork:work(row.effectiveWork),execution:execution(row.execution),latestTurn:recorded(row.latestRecordedTurn),dependencies:[...row.dependencies],blockedBy:[...row.blockedBy],resultUsable:row.resultUsable};
}
function todo(row:ResearchTodoProjection):TodoRow{
  return {id:row.id,title:row.title,status:todoStatus(row.status),startMs:millis(row.startedMs),endMs:millis(row.endedMs),invalidatedMs:millis(row.invalidatedMs),effectiveWork:work(row.effectiveWork),reason:row.invalidatedReason};
}
function attempt(row:ResearchAttemptProjection):ProgressAttemptRow{
  return {id:row.attemptId,status:taskStatus(row.status),times:{claimedMs:millis(row.claimedMs),startedMs:millis(row.startedMs),endedMs:millis(row.endedMs)},actualAgent:actualAgent(row.actualAgent),effectiveWork:work(row.effectiveWork),execution:execution(row.execution),latestTurn:recorded(row.latestRecordedTurn)};
}
interface PageSet<T>{rows:T[];total:number;}
export function projectSnapshot(header:ResearchProgressHeader,tasks:PageSet<ResearchTaskProjection>,todos:PageSet<ResearchTodoProjection>,task?:ResearchTaskProjection,attempts?:PageSet<ResearchAttemptProjection>):ResearchSnapshot{
  const scope=header.scope;
  if(!scope)throw Error('Progress scope unavailable');
  const revision=required(scope.scheduleRevision??scope.projectGeneration,'revision');
  // For project presentation taskId equals projectId ONLY for stale intent binding;
  // the shared renderer suppresses single-task status in project mode.
  const progress={selection:task?'task' as const:'project' as const,projectTitle:header.projectName,taskCounts:count(header.taskProgress),todoCounts:count(task?task.todoProgress:header.todoProgress),transcriptAvailable:false,
    hasMoreTodos:todos.rows.length<todos.total,
    ...(task?{times:times(task.times),actualAgent:actualAgent(task.actualAttemptAgent),effectiveWork:work(task.effectiveWork),execution:execution(task.execution),latestTurn:recorded(task.latestRecordedTurn),attempts:attempts?.rows.map(attempt),hasMoreAttempts:attempts?attempts.rows.length<attempts.total:undefined}:{tasks:tasks.rows.map(projectTask),canSelectTask:tasks.rows.length>0,hasMoreTasks:tasks.rows.length<tasks.total}),
  };
  return {projectId:scope.projectId,taskId:task?.id??scope.projectId,revision,taskTitle:task?.title??header.projectName,status:task?taskStatus(task.status):'pending',role:task?actualRole(task.actualAttemptAgent?.role?.role):undefined,
    progress,todos:todos.rows.map(todo),messages:[],canSend:false,canStop:false,canAttach:false,queueModes:[],queue:[],attachments:[]};
}
type Reader=Pick<ApplicationClient,'canReadProgress'|'isClosed'|'openResearchProgress'|'readResearchProgress'|'releaseResearchProgress'>;
type Kind='tasks'|'todos'|'attempts';
type Rows={tasks:ResearchTaskProjection;todos:ResearchTodoProjection;attempts:ResearchAttemptProjection};
async function boundedPages<K extends Kind>(client:Reader,header:ResearchProgressHeader,selection:ProgressSelectionInput,kind:K,stillCurrent:()=>boolean):Promise<PageSet<Rows[K]>>{
  const rows:Rows[K][]=[];let total=0,pages=0;
  let cursor:ResearchProgressPage['next'];
  const seen=new Set<string>();
  do{
    if(!stillCurrent())throw Error('Research selection superseded');
    const page=await client.readResearchProgress(header,selection,cursor);pages++;
    if(page.rows.case!==kind)throw Error('Research selection mismatch');
    const next=page.rows.value.rows as Rows[K][];
    // Cap all presentation rows, never silently hide that more exist.
    // Pages are 32 max and the presentation cap is a multiple of 32.
    if(rows.length+next.length>MAX_ROWS)throw Error('Research page exceeds display limit');
    for(const row of next){
      const identity='id' in row?row.id:row.attemptId;
      if(seen.has(identity))throw Error('Duplicate retained progress row');seen.add(identity);rows.push(row);
    }
    total=page.total;cursor=page.next;
  }while(cursor&&pages<8&&rows.length+32<=MAX_ROWS);
  return {rows,total};
}
type Active={client:Reader;header:ResearchProgressHeader;tasks:PageSet<ResearchTaskProjection>;snapshot?:ResearchSnapshot};
/** A single project lease, explicit owner selection only. Serial generations
 * discard stale responses; never auto-open/rebind after stale/expired errors. */
export class ResearchProgressModel{
  private current?:Active;
  private generation=0;
  private serial:Promise<unknown>=Promise.resolve();
  get snapshot(){return this.current?.snapshot;}
  /** Read-only exact live project lease, never a caller-supplied wire scope. */
  reviewedBoardProject(projectId:string,revision:number){const active=this.current,s=active?.snapshot,scope=active?.header.scope;if(!active||!s||!scope||active.client.isClosed||s.projectId!==projectId||s.taskId!==projectId||s.progress?.selection!=='project'||s.revision!==revision||scope.projectId!==projectId)return undefined;return {header:active.header,snapshot:s};}
  private async release(){
    const old=this.current;this.current=undefined;
    if(old&&!old.client.isClosed&&old.client.canReadProgress)await old.client.releaseResearchProgress(old.header);
  }
  private enqueue<T>(operation:()=>Promise<T>):Promise<T>{
    const result=this.serial.then(operation);this.serial=result.catch(()=>undefined);return result;
  }
  clear():Promise<void>{++this.generation;if(this.current)this.current.snapshot=undefined;return this.enqueue(()=>this.release());}
  selectProject(client:Reader,project:ResearchSummary):Promise<ResearchSnapshot|undefined>{
    const ticket=++this.generation,valid=()=>ticket===this.generation&&!client.isClosed;
    return this.enqueue(async()=>{
      await this.release();if(!valid())return undefined;
      const header=await client.openResearchProgress(project);
      const active:Active={client,header,tasks:{rows:[],total:0}};this.current=active;
      try{
        if(!valid())throw Error('Research selection superseded');
        active.tasks=header.totalTasks?await boundedPages(client,header,{case:'tasks',value:{}},'tasks',valid):{rows:[],total:0};
        const todos=header.totalTodos?await boundedPages(client,header,{case:'todos',value:{}},'todos',valid):{rows:[],total:0};
        if(!valid())throw Error('Research selection superseded');
        active.snapshot=projectSnapshot(header,active.tasks,todos);
        return active.snapshot;
      }catch(e){await this.release();if(!valid())return undefined;throw e;}
    });
  }
  selectTask(projectId:string,revision:number,taskId:string):Promise<ResearchSnapshot|undefined>{
    // Only the exact previously displayed project view can select a loaded member.
    const active=this.current,s=active?.snapshot;
    if(!active||!s||s.progress?.selection!=='project'||s.projectId!==projectId||s.revision!==revision||!s.progress.canSelectTask)throw Error('Research selection is stale');
    const task=active.tasks.rows.find(t=>t.id===taskId);
    if(!task)throw Error('Task is not in the reviewed project page');
    const ticket=++this.generation,valid=()=>ticket===this.generation&&this.current===active&&!active.client.isClosed;
    return this.enqueue(async()=>{
      try{
        if(!valid())return undefined;
        const todos=await boundedPages(active.client,active.header,{case:'todos',value:{taskId}},'todos',valid);
        const attempts=await boundedPages(active.client,active.header,{case:'attempts',value:{taskId}},'attempts',valid);
        if(!valid())return undefined;
        active.snapshot=projectSnapshot(active.header,active.tasks,todos,task,attempts);return active.snapshot;
      }catch(e){if(this.current===active)await this.release();if(!valid()&&ticket!==this.generation)return undefined;throw e;}
    });
  }
}
