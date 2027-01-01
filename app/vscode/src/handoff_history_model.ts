// Projection into safe display fields only; no raw provider/profile/call,
// endpoint attempt/session epoch, hash, UUID labels or authority is rendered.
import {createHash} from 'node:crypto';
import {toBinary} from '@bufbuild/protobuf';
import {ResearchHandoffEndpointSchema,ResearchHandoffOwnerReplacementSchema,ResearchHandoffRouteSchema,ResearchHandoffKind,ResearchArchiveAvailability,ResearchHandoffEndpointKind,ResearchHandoffDirection,ResearchHandoffState,ResearchTaskStatus,type ResearchHandoffRow,type ResearchHandoffEndpoint,type ResearchProgressHeader,type ResearchProgressCursor} from '../../../crates/litshop-rpc/proto/generated/ts/litshop/application/v1/application_pb';
import {taskDisplayTitle,type ProgressTaskRow} from '../../../ui/webview/src/contracts';
import type {CoordinatorSnapshot} from '../../../ui/webview/src/coordinator-presentation';
import {decodeHandoffHistory,decodeHandoffDetail,decodeHandoffRoute,type HandoffHistory,type HandoffQuery,type HandoffRow,type HandoffOwnerReplacement,type HandoffEndpoint,type HandoffDetailQuery,type HandoffDetail} from '../../../ui/webview/src/handoff-presentation';
import type {ApplicationClient} from './rpc';
type Reader=Pick<ApplicationClient,'canReadHandoffHistory'|'readHandoffHistory'>&Partial<Pick<ApplicationClient,'canReadTaskHistory'|'readTaskHistory'|'readResearchProgress'>>;
const kinds=['','evidence','experiment_plan','result','verification','review_request','review_feedback','phase_report'] as const;
const states=['','queued','offered','retry_pending','exhausted','host_acknowledged','uncertain','api_claimed','api_admitted','api_uncertain'] as const;
const referenceStates=['','attached','missing','detached'] as const;
const verificationCategories=['','literature_authenticity','citation_support','experiment_reproduction','code_reproduction'] as const;
const verificationOutcomes=['','supported','not_supported','inconclusive'] as const;
const number=(v:bigint)=>{const n=Number(v);if(!Number.isSafeInteger(n)||n<0)throw Error('Handoff time unavailable');return n};
/** Raw attempt/session identities stay in the native host. The digest binds
 * lazy details to both immutable endpoints without exposing their epochs. */
const witness=(row:ResearchHandoffRow)=>{if(!row.source||!row.target)throw Error('Missing handoff endpoint');const a=toBinary(ResearchHandoffEndpointSchema,row.source),b=toBinary(ResearchHandoffEndpointSchema,row.target);return createHash('sha256').update(String(a.length)+':').update(a).update(String(b.length)+':').update(b).update(JSON.stringify([row.receiveAttemptId??null,row.receiveSessionEpoch??null,row.admittedTurn?.toString()??null])).update(row.route?toBinary(ResearchHandoffRouteSchema,row.route):new Uint8Array()).update(row.ownerReplacement?toBinary(ResearchHandoffOwnerReplacementSchema,row.ownerReplacement):new Uint8Array()).digest('hex')};
export function projectSignalRoute(row:ResearchHandoffRow){const r=row.route;if(!r)return;const result=decodeHandoffRoute({outputPort:r.outputPort,inputSlot:r.inputSlot,graphRevision:r.graphRevision.toString(),schemaKind:r.schemaKind,schemaVersion:r.schemaVersion,sourceTurn:r.sourceTurn.toString(),protocol:r.originProtocol===1?'native':r.originProtocol===2?'xml':undefined});if(!result)throw Error('Invalid frozen route projection');return result}
/** Canonical replayed replacement origin is a marker, not a new Agent
 * message or a graph signal. It is bound to both exact immutable endpoints. */
export function projectOwnerReplacement(row:ResearchHandoffRow):HandoffOwnerReplacement|undefined{
 const r=row.ownerReplacement;if(!r)return;
 const statuses:Partial<Record<ResearchTaskStatus,HandoffOwnerReplacement['archivedSourceStatus']>>={
  [ResearchTaskStatus.SUCCEEDED]:'completed',[ResearchTaskStatus.FAILED]:'failed',[ResearchTaskStatus.CANCELLED]:'cancelled',[ResearchTaskStatus.INTERRUPTED]:'interrupted'
 };
 const status=statuses[r.archivedSourceStatus];
 if(!r.ownerReviewed||!status||row.route||row.kind!==ResearchHandoffKind.PHASE_REPORT||row.source?.kind!==ResearchHandoffEndpointKind.TASK||row.target?.kind!==ResearchHandoffEndpointKind.TASK||!row.source.attemptId||row.target.attemptId!==undefined||row.source.revision>=row.sequence||row.target.revision!==row.sequence)throw Error('Invalid replayed replacement handoff origin');
 return {ownerReviewed:true,archivedSourceStatus:status};
}
/** The journal's pending destination only acquires a physical identity through
 * its own recorded API claim. A task's current/latest run is never a fallback. */
const received=(row:ResearchHandoffRow,e:ResearchHandoffEndpoint)=>e===row.target&&e.kind===ResearchHandoffEndpointKind.TASK&&[ResearchHandoffState.API_CLAIMED,ResearchHandoffState.API_ADMITTED,ResearchHandoffState.API_UNCERTAIN].includes(row.state)&&!!row.receiveAttemptId&&!!row.receiveSessionEpoch;
const actualAttempt=(row:ResearchHandoffRow,e:ResearchHandoffEndpoint)=>e.attemptId??(received(row,e)?row.receiveAttemptId:undefined);
const actualEpoch=(row:ResearchHandoffRow,e:ResearchHandoffEndpoint)=>e.sessionEpoch??(e===row.source?row.route?.sourceSessionEpoch:received(row,e)&&actualAttempt(row,e)===row.receiveAttemptId?row.receiveSessionEpoch:undefined);
const epochKey=(e:ResearchHandoffEndpoint,attempt:string)=>e.participantId+':'+attempt;
const archived=(t:ProgressTaskRow|undefined)=>!!t&&['completed','failed','cancelled','interrupted','invalidated'].includes(t.status);
const archivedAttempt=(s:ResearchTaskStatus)=>[ResearchTaskStatus.SUCCEEDED,ResearchTaskStatus.FAILED,ResearchTaskStatus.CANCELLED,ResearchTaskStatus.INTERRUPTED,ResearchTaskStatus.INVALIDATED].includes(s);
interface ArchiveWitness{sessionEpoch:string;claimRevision:bigint}
/** Only the exact last physical attempt can open the existing retained archive.
 * The task revision naturally advances after a handoff; the claim and archived
 * epoch, rather than a new latest-task revision, establish the identity. */
function archiveCandidate(row:ResearchHandoffRow,e:ResearchHandoffEndpoint,task:ProgressTaskRow|undefined){
 const attempt=actualAttempt(row,e),epoch=actualEpoch(row,e);
 if(!archived(task)||!task?.taskRevision||BigInt(task.taskRevision)<e.revision||!attempt||task.lastAttemptId!==attempt||!epoch)return;
 if(e===row.target&&(row.receiveAttemptId!==undefined||row.receiveSessionEpoch!==undefined)&&(!received(row,e)||row.receiveAttemptId!==attempt||row.receiveSessionEpoch!==epoch))return;
 return {attempt,epoch,key:epochKey(e,attempt)};
}
export function handoffRow(row:ResearchHandoffRow,tasks:readonly ProgressTaskRow[],coordinator?:CoordinatorSnapshot,generation=row.projectGeneration.toString(),epochs:ReadonlyMap<string,ArchiveWitness>=new Map()):HandoffRow{
 const endpoint=(e:ResearchHandoffEndpoint):HandoffEndpoint=>{
  const currentGeneration=row.projectGeneration.toString()===generation;
  if(e.kind===ResearchHandoffEndpointKind.TASK){
   const task=tasks.find(t=>t.id===e.participantId),candidate=archiveCandidate(row,e,task),proof=candidate&&epochs.get(candidate.key);
   // Initial pending assignment and actual archived attempt are separate.
   // A pending recipient's recorded claim follows its enqueue revision;
   // a source/already-physical endpoint cannot precede its own claim.
   const physical=!!candidate&&!!proof&&proof.sessionEpoch===candidate.epoch&&proof.claimRevision>0n&&proof.claimRevision<=BigInt(task!.taskRevision!)&&(e.attemptId?proof.claimRevision<=e.revision:received(row,e)&&proof.claimRevision>e.revision);
   const direct=!actualAttempt(row,e)&&!actualEpoch(row,e)&&(e!==row.target||row.receiveAttemptId===undefined&&row.receiveSessionEpoch===undefined)&&!task?.lastAttemptId&&task?.taskRevision===e.revision.toString();
   const exact=currentGeneration&&(physical||direct);
   // Current assigned role or AI summary is not the role/title of an earlier
   // attempt. Keep only the authored task name for orientation if known.
   const role=exact?(physical?task?.actualAgent?.role:task?.assignedRole?.role):undefined;
   return {kind:'task',id:e.participantId,location:exact?'exact':task?'historical':'unavailable',...(task?{title:exact?taskDisplayTitle(task.title,task.permanentTitle):task.title}:{}),...(role&&role!=='coordinator'?{role}:{})};
  }
  if(e.kind!==ResearchHandoffEndpointKind.COORDINATOR)throw Error('Unknown endpoint');
  const main=coordinator?.main,same=main?.conversationId===e.participantId;
  // Current Coordinator read projection has no actual actor epoch, so an
  // epoch-bearing event cannot be linked to the current active session by ID.
  const exact=currentGeneration&&same&&main?.revision===e.revision.toString()&&!e.sessionEpoch;
  return {kind:'coordinator',id:e.participantId,role:'coordinator',location:exact?'exact':same?'historical':'unavailable',...(same?{title:exact?(main.title??main.name):main.name}:{})};
 };
 if(!row.source||!row.target||!kinds[row.kind]||!states[row.state])throw Error('Handoff row missing');
 return {eventId:row.eventId,sequence:row.sequence.toString(),generation:row.projectGeneration.toString(),revision:row.revision.toString(),endpointWitness:witness(row),...(row.route?{route:projectSignalRoute(row)}:{}),...(row.ownerReplacement?{ownerReplacement:projectOwnerReplacement(row)}:{}),source:endpoint(row.source),target:endpoint(row.target),direction:row.direction===ResearchHandoffDirection.INCOMING?'incoming':'outgoing',kind:kinds[row.kind] as HandoffRow['kind'],state:states[row.state] as HandoffRow['state'],summary:row.summary,createdMs:number(row.createdMs),updatedMs:number(row.updatedMs),attempts:row.attempts,referenceCount:row.referenceCount,artifactCount:row.artifactCount,todoCount:row.todoCount};
}
export async function readHandoffSnapshot(client:Reader,header:ResearchProgressHeader,q:HandoffQuery,tasks:readonly ProgressTaskRow[],coordinator?:CoordinatorSnapshot):Promise<HandoffHistory>{
 const scope=header.scope;if(!scope||!client.canReadHandoffHistory||scope.projectId!==q.projectId||scope.projectGeneration.toString()!==q.generation||scope.scheduleRevision?.toString()!==String(q.viewRevision))throw Error('Handoff view changed');
 if(q.participant.kind==='task'?!tasks.some(t=>t.id===q.participant.id):coordinator?.main?.conversationId!==q.participant.id)throw Error('Handoff participant unavailable');
 const raw:ResearchHandoffRow[]=[];let cursor=0n,hasMore=false;
 for(let i=0;i<8;i++){
  const p=await client.readHandoffHistory(header,q.participant.id,cursor);
  raw.push(...p.rows);hasMore=p.nextAfterSequence!==undefined;if(!hasMore)break;
  if(p.nextAfterSequence!<=cursor)throw Error('Handoff cursor changed');cursor=p.nextAfterSequence!;
 }
 // A completed/retained child attempt can prove its physical session epoch
 // even after task revision advances. No epoch guessing or retry rebinding.
 // At most 16 exact archive candidates on this already held read view.
 const epochs=new Map<string,ArchiveWitness>(),candidates=new Map<string,{endpoint:ResearchHandoffEndpoint;attempt:string}>();
 for(const row of raw){if(row.projectGeneration.toString()!==q.generation)continue;for(const e of [row.source,row.target])if(e?.kind===ResearchHandoffEndpointKind.TASK){const c=archiveCandidate(row,e,tasks.find(t=>t.id===e.participantId));if(c&&candidates.size<16)candidates.set(c.key,{endpoint:e,attempt:c.attempt})}}
 if(client.canReadTaskHistory&&client.readTaskHistory&&client.readResearchProgress)for(const [key,{endpoint:e,attempt}] of candidates){
  try{let cursor:ResearchProgressCursor|undefined;let claim:bigint|undefined;
   for(let page=0;page<8;page++){const p=await client.readResearchProgress(header,{case:'attempts',value:{taskId:e.participantId}},cursor);if(p.rows.case!=='attempts')break;const row=p.rows.value.rows.find(a=>a.taskId===e.participantId&&a.attemptId===attempt);if(row){if(archivedAttempt(row.status)&&row.claimRevision>0n)claim=row.claimRevision;break}if(!p.next)break;cursor=p.next}
   if(claim!==undefined){const page=await client.readTaskHistory(header,e.participantId,attempt,claim,undefined,1);if(page.taskId===e.participantId&&page.attemptId===attempt&&page.claimRevision===claim&&page.availability===ResearchArchiveAvailability.AVAILABLE&&page.sessionEpoch)epochs.set(key,{sessionEpoch:page.sessionEpoch,claimRevision:claim})}
  }catch{/* No archive proof: the historical endpoint stays non-clickable. */}
 }
 const rows=raw.map(r=>handoffRow(r,tasks,coordinator,q.generation,epochs));
 const history=decodeHandoffHistory({...q,rows,hasMore});if(!history)throw Error('Handoff presentation invalid');return history;
}
export async function readHandoffDetailSnapshot(client:Reader,header:ResearchProgressHeader,q:HandoffDetailQuery,row:HandoffRow):Promise<HandoffDetail>{
 const p=await client.readHandoffHistory(header,q.participant.id,0n,1,q.eventId),r=p.rows[0],d=r?.detail;
 if(!d||!r||!row.endpointWitness||witness(r)!==row.endpointWitness||r.eventId!==row.eventId||r.revision.toString()!==row.revision||r.sequence.toString()!==row.sequence||r.projectGeneration.toString()!==row.generation||r.source?.participantId!==row.source.id||r.target?.participantId!==row.target.id||r.source.kind!==(row.source.kind==='task'?ResearchHandoffEndpointKind.TASK:ResearchHandoffEndpointKind.COORDINATOR)||r.target.kind!==(row.target.kind==='task'?ResearchHandoffEndpointKind.TASK:ResearchHandoffEndpointKind.COORDINATOR)||kinds[r.kind]!==row.kind||states[r.state]!==row.state||r.summary!==row.summary||number(r.createdMs)!==row.createdMs||number(r.updatedMs)!==row.updatedMs||r.attempts!==row.attempts||r.referenceCount!==row.referenceCount||r.artifactCount!==row.artifactCount||r.todoCount!==row.todoCount)throw Error('Handoff detail changed');
 const detail=decodeHandoffDetail({...q,references:d.references.map(v=>({status:referenceStates[v.status],...(v.doi?{doi:v.doi}:{}),...(v.locator.case==='pdfPage'?{page:v.locator.value}:v.locator.case==='sectionTitle'?{section:v.locator.value}:{})})),
  artifacts:d.artifacts.map(v=>v.relativePath),todoCount:d.remainingTodoIds.length,...(d.verification?{verification:{category:verificationCategories[d.verification.category],outcome:verificationOutcomes[d.verification.outcome],summary:d.verification.summary,referenceCount:d.verification.referenceIds.length,artifactCount:d.verification.artifactPaths.length}}:{})},q,row);
 if(!detail)throw Error('Handoff detail invalid');return detail;
}
