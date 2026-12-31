import {CoordinatorHistoryOrigin,ResearchArchiveAvailability,ResearchTurnOutcome,ResearchTokenBasis,TaskCompletionOutcome,type TaskCompletionReceipt,type ResearchToolCounts,type ResearchProgressHeader,type CoordinatorHistoryPage,type TaskHistoryPage,type CoordinatorHistoryChunk,type CoordinatorHistoryCursor} from '../../../crates/litshop-rpc/proto/generated/ts/litshop/application/v1/application_pb';
import type {ApplicationClient} from './rpc';
import type {CoordinatorSnapshot} from '../../../ui/webview/src/coordinator-presentation';
import {decodeCoordinatorHistory,decodeTaskHistory,MAX_HISTORY_TEXT_BYTES,type TaskHistorySnapshot,type CoordinatorHistorySnapshot,type CoordinatorHistoryTurn,type HistoryMetrics,type TaskCompletionSnapshot} from '../../../ui/webview/src/coordinator-history-presentation';
type Reader=Pick<ApplicationClient,'canReadCoordinatorHistory'|'readCoordinatorHistory'>;
const safe=(v:bigint|undefined)=>v===undefined||v>BigInt(Number.MAX_SAFE_INTEGER)?undefined:Number(v);
const rate=(v:number|undefined)=>v===undefined||!Number.isFinite(v)||v<0?undefined:v;
const outcome=(v:ResearchTurnOutcome|undefined)=>({[ResearchTurnOutcome.COMPLETED]:'completed',[ResearchTurnOutcome.CANCELLED]:'cancelled',[ResearchTurnOutcome.FAILED]:'failed',[ResearchTurnOutcome.INTERRUPTED]:'interrupted',[ResearchTurnOutcome.CANCELLED_BEFORE_DISPATCH]:'cancelled_before_dispatch'} as const)[v as ResearchTurnOutcome.COMPLETED|ResearchTurnOutcome.CANCELLED|ResearchTurnOutcome.FAILED|ResearchTurnOutcome.INTERRUPTED|ResearchTurnOutcome.CANCELLED_BEFORE_DISPATCH];
// Keep each actual tool source separate: provider and native telemetry may
// refer to the same operation and must never be added as if distinct calls.
function toolCounts(t?:ResearchToolCounts){
 if(!t)return undefined;
 const started=safe(t.started),completed=safe(t.completed),failed=safe(t.failed),denied=safe(t.denied),unresolved=safe(t.unresolved);
 return started===undefined||completed===undefined||failed===undefined||denied===undefined||unresolved===undefined?undefined:{started,completed,failed,denied,unresolved};
}
const basis=(v:ResearchTokenBasis):HistoryMetrics['tokenBasis']=>({[ResearchTokenBasis.PROVIDER_TURN]:'provider_turn',[ResearchTokenBasis.OBSERVED_MODEL_CALLS]:'observed_model_calls',[ResearchTokenBasis.LEGACY_RESPONSE_UNKNOWN_SCOPE]:'legacy_response_unknown_scope',[ResearchTokenBasis.UNREPORTED]:'unreported'} as const)[v as 1|2|3|4];
const metrics=(c:CoordinatorHistoryChunk):HistoryMetrics|undefined=>{const st=c.telemetry?.statistics;if(!st)return;const calls=safe(st.observedModelCalls);if(calls===undefined)return;return {observedModelCalls:calls,read:safe(st.tokens?.read),write:safe(st.tokens?.write),readCache:safe(st.tokens?.readCache),writeCache:safe(st.tokens?.writeCache),inputTotal:safe(st.tokens?.inputTotal),averageTps:rate(st.averageTps),peakTps:rate(st.maxTps),rpm:rate(st.rpm),cacheHitPercent:rate(st.cacheHitPercent),tokenBasis:basis(st.tokenBasis),providerTools:toolCounts(st.tools?.provider),nativeTools:toolCounts(st.tools?.native),toolRounds:safe(st.tools?.rounds),toolCountsTruncated:st.tools?.truncated,elapsedMs:safe(st.elapsedMs)}};

const model=(c:CoordinatorHistoryChunk)=>{const s=c.telemetry?.reportedModel;return s&&s.length<=128&&!s.includes('://')&&!/^[\/\\]|[\r\n\t]|(?:api[_-]?key|token|secret)[=:]/i.test(s)?s:undefined};
const sameTurn=(a:CoordinatorHistoryChunk,b:CoordinatorHistoryChunk)=>a.turnIndex===b.turnIndex&&a.sessionEpoch===b.sessionEpoch&&a.turn===b.turn&&a.projectGeneration===b.projectGeneration&&a.profileName===b.profileName&&a.startedMs===b.startedMs&&a.endedMs===b.endedMs&&a.outcome===b.outcome;
export async function readCoordinatorHistorySnapshot(client:Reader,header:ResearchProgressHeader,coordinator:CoordinatorSnapshot):Promise<CoordinatorHistorySnapshot>{
 const scope=header.scope,main=coordinator.main;if(!scope||!main||!client.canReadCoordinatorHistory||coordinator.projectId!==scope.projectId||coordinator.generation!==scope.projectGeneration.toString())throw Error('Coordinator history unavailable');
 const base={projectId:coordinator.projectId,generation:coordinator.generation,viewRevision:coordinator.viewRevision,conversationId:main.conversationId,mainRevision:main.revision};
 const body=await assembleHistory(cursor=>client.readCoordinatorHistory(header,main.conversationId,BigInt(main.revision),cursor));
 const result=decodeCoordinatorHistory({...base,...body});if(!result)throw Error('Invalid Coordinator archive presentation');return result;
}
type TaskReader=Pick<ApplicationClient,'canReadTaskHistory'|'readTaskHistory'>;
export async function readTaskHistorySnapshot(client:TaskReader,header:ResearchProgressHeader,taskId:string,attemptId:string,claimRevision:bigint,viewRevision:number):Promise<TaskHistorySnapshot>{
 const scope=header.scope;if(!scope||!client.canReadTaskHistory)throw Error('Task archive unavailable');
 const base={projectId:scope.projectId,generation:scope.projectGeneration.toString(),viewRevision,taskId,attemptId,claimRevision:claimRevision.toString()};
 const body=await assembleHistory(cursor=>client.readTaskHistory(header,taskId,attemptId,claimRevision,cursor),{taskId,attemptId,claimRevision,scheduleRevision:scope.scheduleRevision});
 const result=decodeTaskHistory({...base,...body});if(!result)throw Error('Invalid task archive presentation');return result;
}
type CompletionScope={taskId:string;attemptId:string;claimRevision:bigint;scheduleRevision?:bigint};
const uuid=(s:string)=>s!=='00000000-0000-0000-0000-000000000000'&&/^[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}$/.test(s);
function completionProjection(w:TaskCompletionReceipt,scope:CompletionScope):TaskCompletionSnapshot {
 // The initial page is bound to an already issued exact child attempt.
 // No arbitrary reported completion (including assistant text) can mint a
 // report; the Rust host verifies the persisted lifecycle receipt.
 const committedMs=safe(w.committedMs);
 const outcome=({[TaskCompletionOutcome.COMPLETED]:'completed',[TaskCompletionOutcome.FAILED]:'failed',[TaskCompletionOutcome.BLOCKED]:'blocked'} as const)[w.outcome as 1|2|3];
 if(w.toolName!=='complete'||w.taskId!==scope.taskId||w.attemptId!==scope.attemptId||w.claimRevision!==scope.claimRevision||w.journalSequence<=scope.claimRevision||scope.scheduleRevision===undefined||w.journalSequence>scope.scheduleRevision||committedMs===undefined||committedMs<1||!outcome||((w.duplicateAssistantEpoch===undefined)!==(w.duplicateAssistantTurn===undefined))||w.duplicateAssistantEpoch!==undefined&&!uuid(w.duplicateAssistantEpoch)||w.duplicateAssistantTurn!==undefined&&w.duplicateAssistantTurn<1n)throw Error('Invalid exact completion receipt');
 const timing=w.actualTiming;let actualTiming:TaskCompletionSnapshot['actualTiming'];
 if(timing){const startedMs=safe(timing.startedMs),endedMs=safe(timing.endedMs),elapsedMs=safe(timing.elapsedMs);
  if(!uuid(timing.sessionEpoch)||timing.turn<1n||!/^[a-f0-9]{64}$/.test(timing.callSha256)||startedMs===undefined||startedMs<1||endedMs===undefined||endedMs<startedMs||elapsedMs===undefined||timing.outcome!=='returned')throw Error('Invalid exact completion invocation');
  actualTiming={startedMs,endedMs,elapsedMs};
 }
 return {toolName:'complete',journalSequence:w.journalSequence.toString(),committedMs,outcome,report:w.report,checklist:w.checklist.map(x=>({item:x.item,done:x.done})),dependencies:w.dependencies.map(x=>({id:x.id,resolved:x.resolved})),...(actualTiming?{actualTiming}:{})};
}
async function assembleHistory(read:(cursor?:CoordinatorHistoryCursor)=>Promise<CoordinatorHistoryPage|TaskHistoryPage>,completionScope?:CompletionScope){
 let total:number|undefined,cursor:CoordinatorHistoryCursor|undefined,turn:CoordinatorHistoryTurn|undefined,first:CoordinatorHistoryChunk|undefined,offset=0,bytes=0,pages=0;const turns:CoordinatorHistoryTurn[]=[];let completionWire:TaskCompletionReceipt|undefined,completion:TaskCompletionSnapshot|undefined;let availability:CoordinatorHistorySnapshot['availability']='unavailable';
 outer:do{
   const page=await read(cursor);
   if('completion'in page&&page.completion!==undefined){
     if(cursor!==undefined||completionWire||!completionScope)throw Error('Unexpected completion receipt page');
     if(page.completion.duplicateAssistantEpoch!==undefined&&(page.availability!==ResearchArchiveAvailability.AVAILABLE||page.totalTurns!==1||page.sessionEpoch!==page.completion.duplicateAssistantEpoch))throw Error('Invalid duplicate completion witness');
     if(page.completion.actualTiming&&(page.availability!==ResearchArchiveAvailability.AVAILABLE||page.sessionEpoch!==page.completion.actualTiming.sessionEpoch))throw Error('Invalid completion invocation scope');
     completionWire=page.completion;completion=completionProjection(completionWire,completionScope);
   }
   if(total!==undefined&&total!==page.totalTurns)throw Error('Coordinator archive changed');total=page.totalTurns;
   availability=({[ResearchArchiveAvailability.AVAILABLE]:'available',[ResearchArchiveAvailability.MISSING]:'missing',[ResearchArchiveAvailability.UNAVAILABLE]:'unavailable'} as const)[page.availability as ResearchArchiveAvailability.AVAILABLE|ResearchArchiveAvailability.MISSING|ResearchArchiveAvailability.UNAVAILABLE];
   for(const c of page.chunks){
     if(turns.length>=128||bytes+Buffer.byteLength(c.text)>MAX_HISTORY_TEXT_BYTES)break outer;
     if(!turn){if(c.turnIndex!==turns.length||c.origin!==CoordinatorHistoryOrigin.HUMAN||c.byteOffset!==0)throw Error('Unexpected history turn start');const startedMs=safe(c.startedMs),endedMs=safe(c.endedMs);if(startedMs===undefined||c.endedMs!==undefined&&endedMs===undefined)throw Error('Invalid history time');turn={index:c.turnIndex,startedMs,endedMs,outcome:outcome(c.outcome),profileName:c.profileName,userText:''};first=c;offset=0;}
     if(!first||!sameTurn(first,c)||c.byteOffset!==offset)throw Error('Coordinator archive identity changed');
     const size=Buffer.byteLength(c.text);bytes+=size;offset+=size;
     if(c.origin===CoordinatorHistoryOrigin.HUMAN)turn.userText+=c.text;else{if(c.byteOffset===0){const m=metrics(c);if(m){turn.metrics=m;turn.model=model(c)}turn.assistantText=''}turn.assistantText=(turn.assistantText??'')+c.text;if(c.sourceTruncated)turn.sourceTruncated=true}
     if(c.messageComplete){offset=0;if(c.origin===CoordinatorHistoryOrigin.ASSISTANT||c.endedMs===undefined){
       if(completion&&completionWire?.duplicateAssistantEpoch===first.sessionEpoch&&completionWire.duplicateAssistantTurn===first.turn&&turn.endedMs!==undefined&&turn.assistantText===completion.report&&!turn.sourceTruncated)completion.duplicateTurnIndex=turn.index;
       turns.push(turn);turn=undefined;first=undefined;
     }}
   }cursor=page.next;
 }while(cursor&&++pages<128);
 return {totalTurns:total??0,availability,turns,hasMore:turns.length<(total??0),...(completion?{completion}:{})};
}
