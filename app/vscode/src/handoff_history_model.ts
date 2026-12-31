// Projection into safe display fields only; no raw provider/profile/call,
// endpoint attempt/session epoch, hash, UUID labels or authority is rendered.
import {ResearchHandoffEndpointKind,ResearchHandoffDirection,type ResearchHandoffRow,type ResearchHandoffEndpoint,type ResearchProgressHeader} from '../../../crates/litshop-rpc/proto/generated/ts/litshop/application/v1/application_pb';
import {taskDisplayTitle,type ProgressTaskRow} from '../../../ui/webview/src/contracts';
import type {CoordinatorSnapshot} from '../../../ui/webview/src/coordinator-presentation';
import {decodeHandoffHistory,decodeHandoffDetail,type HandoffHistory,type HandoffQuery,type HandoffRow,type HandoffEndpoint,type HandoffDetailQuery,type HandoffDetail} from '../../../ui/webview/src/handoff-presentation';
import type {ApplicationClient} from './rpc';
type Reader=Pick<ApplicationClient,'canReadHandoffHistory'|'readHandoffHistory'>;
const kinds=['','evidence','experiment_plan','result','verification','review_request','review_feedback','phase_report'] as const;
const states=['','queued','offered','retry_pending','exhausted','host_acknowledged','uncertain','api_claimed','api_admitted','api_uncertain'] as const;
const referenceStates=['','attached','missing','detached'] as const;
const verificationCategories=['','literature_authenticity','citation_support','experiment_reproduction','code_reproduction'] as const;
const verificationOutcomes=['','supported','not_supported','inconclusive'] as const;
const number=(v:bigint)=>{const n=Number(v);if(!Number.isSafeInteger(n)||n<0)throw Error('Handoff time unavailable');return n};
export function handoffRow(row:ResearchHandoffRow,tasks:readonly ProgressTaskRow[],coordinator?:CoordinatorSnapshot):HandoffRow{
 const endpoint=(e:ResearchHandoffEndpoint):HandoffEndpoint=>{
  if(e.kind===ResearchHandoffEndpointKind.TASK){
   const task=tasks.find(t=>t.id===e.participantId),role=task?.actualAgent?.role??task?.assignedRole?.role;
   return {kind:'task',id:e.participantId,...(task?{title:taskDisplayTitle(task.title,task.committedSummary)}:{}),...(role&&role!=='coordinator'?{role}:{})};
  }
  if(e.kind!==ResearchHandoffEndpointKind.COORDINATOR)throw Error('Unknown endpoint');
  const main=coordinator?.main;return {kind:'coordinator',id:e.participantId,role:'coordinator',...(main?.conversationId===e.participantId?{title:main.title??main.name}:{})};
 };
 if(!row.source||!row.target||!kinds[row.kind]||!states[row.state])throw Error('Handoff row missing');
 return {eventId:row.eventId,sequence:row.sequence.toString(),generation:row.projectGeneration.toString(),revision:row.revision.toString(),source:endpoint(row.source),target:endpoint(row.target),direction:row.direction===ResearchHandoffDirection.INCOMING?'incoming':'outgoing',kind:kinds[row.kind] as HandoffRow['kind'],state:states[row.state] as HandoffRow['state'],summary:row.summary,createdMs:number(row.createdMs),updatedMs:number(row.updatedMs),attempts:row.attempts,referenceCount:row.referenceCount,artifactCount:row.artifactCount,todoCount:row.todoCount};
}
export async function readHandoffSnapshot(client:Reader,header:ResearchProgressHeader,q:HandoffQuery,tasks:readonly ProgressTaskRow[],coordinator?:CoordinatorSnapshot):Promise<HandoffHistory>{
 const scope=header.scope;if(!scope||!client.canReadHandoffHistory||scope.projectId!==q.projectId||scope.projectGeneration.toString()!==q.generation||scope.scheduleRevision?.toString()!==String(q.viewRevision))throw Error('Handoff view changed');
 if(q.participant.kind==='task'?!tasks.some(t=>t.id===q.participant.id):coordinator?.main?.conversationId!==q.participant.id)throw Error('Handoff participant unavailable');
 const rows:HandoffRow[]=[];let cursor=0n,hasMore=false;
 for(let i=0;i<8;i++){
  const p=await client.readHandoffHistory(header,q.participant.id,cursor);
  rows.push(...p.rows.map(r=>handoffRow(r,tasks,coordinator)));hasMore=p.nextAfterSequence!==undefined;if(!hasMore)break;
  if(p.nextAfterSequence!<=cursor)throw Error('Handoff cursor changed');cursor=p.nextAfterSequence!;
 }
 const history=decodeHandoffHistory({...q,rows,hasMore});if(!history)throw Error('Handoff presentation invalid');return history;
}
export async function readHandoffDetailSnapshot(client:Reader,header:ResearchProgressHeader,q:HandoffDetailQuery,row:HandoffRow):Promise<HandoffDetail>{
 const p=await client.readHandoffHistory(header,q.participant.id,0n,1,q.eventId),r=p.rows[0],d=r?.detail;
 if(!d||!r||r.eventId!==row.eventId||r.revision.toString()!==row.revision||r.sequence.toString()!==row.sequence||r.projectGeneration.toString()!==row.generation||r.source?.participantId!==row.source.id||r.target?.participantId!==row.target.id||r.source.kind!==(row.source.kind==='task'?ResearchHandoffEndpointKind.TASK:ResearchHandoffEndpointKind.COORDINATOR)||r.target.kind!==(row.target.kind==='task'?ResearchHandoffEndpointKind.TASK:ResearchHandoffEndpointKind.COORDINATOR)||kinds[r.kind]!==row.kind||states[r.state]!==row.state||r.summary!==row.summary||number(r.createdMs)!==row.createdMs||number(r.updatedMs)!==row.updatedMs||r.attempts!==row.attempts||r.referenceCount!==row.referenceCount||r.artifactCount!==row.artifactCount||r.todoCount!==row.todoCount)throw Error('Handoff detail changed');
 const detail=decodeHandoffDetail({...q,references:d.references.map(v=>({status:referenceStates[v.status],...(v.doi?{doi:v.doi}:{}),...(v.locator.case==='pdfPage'?{page:v.locator.value}:v.locator.case==='sectionTitle'?{section:v.locator.value}:{})})),
  artifacts:d.artifacts.map(v=>v.relativePath),todoCount:d.remainingTodoIds.length,...(d.verification?{verification:{category:verificationCategories[d.verification.category],outcome:verificationOutcomes[d.verification.outcome],summary:d.verification.summary,referenceCount:d.verification.referenceIds.length,artifactCount:d.verification.artifactPaths.length}}:{})},q,row);
 if(!detail)throw Error('Handoff detail invalid');return detail;
}
