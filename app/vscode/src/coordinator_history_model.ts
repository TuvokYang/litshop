import {CoordinatorHistoryOrigin,ResearchArchiveAvailability,ResearchTurnOutcome,type ResearchProgressHeader,type CoordinatorHistoryPage,type TaskHistoryPage,type CoordinatorHistoryChunk,type CoordinatorHistoryCursor} from '../../../crates/litshop-rpc/proto/generated/ts/litshop/application/v1/application_pb';
import type {ApplicationClient} from './rpc';
import type {CoordinatorSnapshot} from '../../../ui/webview/src/coordinator-presentation';
import {decodeCoordinatorHistory,decodeTaskHistory,MAX_HISTORY_TEXT_BYTES,type TaskHistorySnapshot,type CoordinatorHistorySnapshot,type CoordinatorHistoryTurn,type HistoryMetrics} from '../../../ui/webview/src/coordinator-history-presentation';
type Reader=Pick<ApplicationClient,'canReadCoordinatorHistory'|'readCoordinatorHistory'>;
const safe=(v:bigint|undefined)=>v===undefined||v>BigInt(Number.MAX_SAFE_INTEGER)?undefined:Number(v);
const rate=(v:number|undefined)=>v===undefined||!Number.isFinite(v)||v<0?undefined:v;
const outcome=(v:ResearchTurnOutcome|undefined)=>({[ResearchTurnOutcome.COMPLETED]:'completed',[ResearchTurnOutcome.CANCELLED]:'cancelled',[ResearchTurnOutcome.FAILED]:'failed',[ResearchTurnOutcome.INTERRUPTED]:'interrupted'} as const)[v as ResearchTurnOutcome.COMPLETED|ResearchTurnOutcome.CANCELLED|ResearchTurnOutcome.FAILED|ResearchTurnOutcome.INTERRUPTED];
const metrics=(c:CoordinatorHistoryChunk):HistoryMetrics|undefined=>{const st=c.telemetry?.statistics;if(!st)return;const calls=safe(st.observedModelCalls);if(calls===undefined)return;return {observedModelCalls:calls,read:safe(st.tokens?.read),write:safe(st.tokens?.write),readCache:safe(st.tokens?.readCache),writeCache:safe(st.tokens?.writeCache),inputTotal:safe(st.tokens?.inputTotal),averageTps:rate(st.averageTps),peakTps:rate(st.maxTps),rpm:rate(st.rpm),cacheHitPercent:rate(st.cacheHitPercent)}};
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
 const body=await assembleHistory(cursor=>client.readTaskHistory(header,taskId,attemptId,claimRevision,cursor));
 const result=decodeTaskHistory({...base,...body});if(!result)throw Error('Invalid task archive presentation');return result;
}
async function assembleHistory(read:(cursor?:CoordinatorHistoryCursor)=>Promise<CoordinatorHistoryPage|TaskHistoryPage>){
 let total:number|undefined,cursor:CoordinatorHistoryCursor|undefined,turn:CoordinatorHistoryTurn|undefined,first:CoordinatorHistoryChunk|undefined,offset=0,bytes=0,pages=0;const turns:CoordinatorHistoryTurn[]=[];let availability:CoordinatorHistorySnapshot['availability']='unavailable';
 outer:do{
   const page=await read(cursor);
   if(total!==undefined&&total!==page.totalTurns)throw Error('Coordinator archive changed');total=page.totalTurns;
   availability=({[ResearchArchiveAvailability.AVAILABLE]:'available',[ResearchArchiveAvailability.MISSING]:'missing',[ResearchArchiveAvailability.UNAVAILABLE]:'unavailable'} as const)[page.availability as ResearchArchiveAvailability.AVAILABLE|ResearchArchiveAvailability.MISSING|ResearchArchiveAvailability.UNAVAILABLE];
   for(const c of page.chunks){
     if(turns.length>=128||bytes+Buffer.byteLength(c.text)>MAX_HISTORY_TEXT_BYTES)break outer;
     if(!turn){if(c.turnIndex!==turns.length||c.origin!==CoordinatorHistoryOrigin.HUMAN||c.byteOffset!==0)throw Error('Unexpected history turn start');const startedMs=safe(c.startedMs),endedMs=safe(c.endedMs);if(startedMs===undefined||c.endedMs!==undefined&&endedMs===undefined)throw Error('Invalid history time');turn={index:c.turnIndex,startedMs,endedMs,outcome:outcome(c.outcome),profileName:c.profileName,userText:''};first=c;offset=0;}
     if(!first||!sameTurn(first,c)||c.byteOffset!==offset)throw Error('Coordinator archive identity changed');
     const size=Buffer.byteLength(c.text);bytes+=size;offset+=size;
     if(c.origin===CoordinatorHistoryOrigin.HUMAN)turn.userText+=c.text;else{if(c.byteOffset===0){const m=metrics(c);if(m){turn.metrics=m;turn.model=model(c)}turn.assistantText=''}turn.assistantText=(turn.assistantText??'')+c.text;if(c.sourceTruncated)turn.sourceTruncated=true}
     if(c.messageComplete){offset=0;if(c.origin===CoordinatorHistoryOrigin.ASSISTANT||c.endedMs===undefined){turns.push(turn);turn=undefined;first=undefined;}}
   }cursor=page.next;
 }while(cursor&&++pages<128);
 return {totalTurns:total??0,availability,turns,hasMore:turns.length<(total??0)};
}
