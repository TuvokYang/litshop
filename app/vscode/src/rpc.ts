import {projectOwnerReplacement} from './handoff_history_model';
import { spawn, type ChildProcessWithoutNullStreams } from 'node:child_process';
import path from 'node:path';
import { createHash, randomUUID } from 'node:crypto';
import { realpath, stat } from 'node:fs/promises';
import {projectEvidencePage,projectVerification} from './research_evidence_model';
import {projectResearchResult} from './research_result_model';
import {validPermanentTaskTitle} from '../../../ui/webview/src/contracts';
import {validSealedResultPage,RESULT_CANDIDATE_LIMIT} from './sealed_result_list';
import { create, fromBinary, toBinary, type MessageInitShape } from '@bufbuild/protobuf';
import {
  ApplicationRequestSchema, FrameSchema, HostResponseSchema, EditableMetadataSchema, MutationReviewSchema, ReviewMetadataMutationSchema, InspectMetadataRecoverySchema, RecoveryStatusSchema, RecoveryReviewSchema, ResearchProgressScopeSchema, ResearchProgressHeaderSchema, ResearchProgressSelectionSchema, ResearchProgressCursorSchema, ResearchProgressEventKind, ResearchEvidenceSelection, ResearchHandoffDirection, ResearchHandoffEndpointKind, ResearchHandoffKind, ResearchHandoffState, ResearchHandoffReferenceStatus, ResearchHandoffVerificationCategory, ResearchHandoffVerificationOutcome, ResearchTaskStatus, ResearchTodoStatus, ResearchRole, CoordinatorPageKind, CoordinatorRecordedPhase, CoordinatorHistoryCursorSchema, CoordinatorHistoryOrigin, ResearchArchiveAvailability, ResearchTurnOutcome, PreviewAvailability, DocumentKind, MutationDisposition, RecoveryState, RecoveryAction,
  type SealedResearchResultsPage, type SealedResultCursor, type ApplicationResponse, type Capabilities, type Frame, type ItemCursor, type ItemPage, type ItemDetail, type ResearchPage,
  type EditableMetadata, type MutationReview, type MutationReceipt, type EventCursor, type CommittedEvents,
  type InspectMetadataRecovery, type RecoveryStatus, type RecoveryReview, type RecoveryOutcome,
  IndependentWorkspaceState, type IndependentChatSummary, type IndependentChatPage, type IndependentChatHistory, type IndependentChatCursor,
  type ResearchSummary, type ResearchProgressHeader, type ResearchProgressScope, type ResearchProgressPage, type ResearchProgressEventsPage, type HandoffHistoryPage, type BoardSignalsPage,type ResearchEvidencePage,type ResearchHandoffRow,type ResearchHandoffEndpoint, type CoordinatorProgressPage, type CoordinatorHistoryPage, type TaskHistoryPage, type CoordinatorHistoryCursor, type ResearchRoleReceipt, type CoordinatorRecordedText, type ResearchProgressSelection, type ResearchProgressCursor,
} from '../../../crates/litshop-rpc/proto/generated/ts/litshop/application/v1/application_pb';

export const MAX_FRAME = 512 * 1024;
const MAX_ID = BigInt(Number.MAX_SAFE_INTEGER);
const MAX_PENDING = 16;
type Method = NonNullable<MessageInitShape<typeof ApplicationRequestSchema>['method']>;
type Result = ApplicationResponse['result'];
type ResponseValues = { sealedResearchResultsPage:SealedResearchResultsPage; itemPage:ItemPage; itemDetail:ItemDetail; researchPage:ResearchPage; mutationReview:MutationReview; mutationReceipt:MutationReceipt; completed:object; committedEvents:CommittedEvents; recoveryStatus:RecoveryStatus; recoveryReview:RecoveryReview; recoveryOutcome:RecoveryOutcome; researchProgressOpened:ResearchProgressHeader; researchProgressPage:ResearchProgressPage; researchProgressEventsPage:ResearchProgressEventsPage; coordinatorProgressPage:CoordinatorProgressPage; coordinatorHistoryPage:CoordinatorHistoryPage; taskHistoryPage:TaskHistoryPage; handoffHistoryPage:HandoffHistoryPage; boardSignalsPage:BoardSignalsPage; researchEvidencePage:ResearchEvidencePage; independentChatPage:IndependentChatPage; independentChatHistory:IndependentChatHistory; independentChatCreated:IndependentChatSummary };
export type MetadataInput=MessageInitShape<typeof EditableMetadataSchema>;
export type ProgressSelectionInput=NonNullable<MessageInitShape<typeof ResearchProgressSelectionSchema>['kind']>;
export type RecoveryTarget={operationId:string;reviewSha256:string;original?:MutationOperation};
export type MutationOperation = {kind:"create";operationId:string;after:EditableMetadata}|{kind:"edit";operationId:string;detail:ItemDetail;after:EditableMetadata};
export type HostProbe = { preview(kind: DocumentKind): PreviewAvailability };
export type Scope = { executable: string; library: string; researchBase?: string; progressArchiveBase?:string; independentChatRoot?:string; independentChatWorkspaceBase?:string; metadataWrites?: true };
export { DocumentKind, PreviewAvailability, MutationDisposition, RecoveryState, RecoveryAction };
export class RpcProblem extends Error {
  constructor(message: string, readonly code?: number) { super(message); }
}
function demand(ok: unknown, message: string): asserts ok {
  if (!ok) throw new RpcProblem(message);
}

function readVarint(buf: Uint8Array, cursor: { at: number }): bigint {
  let value = 0n;
  for (let i = 0; i < 10; ++i) {
    demand(cursor.at < buf.length, 'Truncated RPC varint');
    const byte = buf[cursor.at++];
    demand(i !== 9 || byte <= 1, 'Invalid RPC varint');
    value |= BigInt(byte & 127) << BigInt(7 * i);
    if (!(byte & 128)) return value;
  }
  throw new RpcProblem('Invalid RPC varint');
}
/** Reject protobuf singular-field merging at the security-critical envelope, as Rust does. */
export function verifyEnvelope(bytes: Uint8Array) {
  const c = { at: 0 }, direction = readVarint(bytes, c);
  demand(direction >= 10n && direction <= 42n && direction % 8n === 2n, 'Invalid RPC direction');
  const size = readVarint(bytes, c);
  demand(size === BigInt(bytes.length - c.at), 'Ambiguous RPC direction');
  let id = false, operation = false;
  while (c.at < bytes.length) {
    const key = readVarint(bytes, c), tag = key >> 3n, wire = key & 7n;
    if (tag === 1n) {
      demand(!id && wire === 0n, 'Duplicate or invalid RPC ID');
      const val = readVarint(bytes, c);
      demand(val > 0n && val <= MAX_ID, 'Invalid RPC ID');
      id = true;
    } else {
      demand(tag >= 2n && wire === 2n && !operation, 'Ambiguous RPC operation');
      const len = readVarint(bytes, c);
      demand(len <= BigInt(bytes.length - c.at), 'Truncated RPC operation');
      c.at += Number(len); operation = true;
    }
  }
  demand(id && operation, 'Incomplete RPC envelope');
}
export function encode(frame: MessageInitShape<typeof FrameSchema>): Buffer {
  const raw = toBinary(FrameSchema, create(FrameSchema, frame));
  demand(raw.length > 0 && raw.length <= MAX_FRAME, 'RPC frame exceeds limit');
  verifyEnvelope(raw);
  const data = Buffer.allocUnsafe(raw.length + 4);
  data.writeUInt32BE(raw.length, 0); data.set(raw, 4);
  return data;
}
/** Copies at most a single bounded frame, including partial/multiple chunks. */
export class FrameDecoder {
  private header = Buffer.alloc(4);
  private headerUsed = 0;
  private payload?: Buffer;
  private used = 0;
  constructor(private readonly onFrame: (frame: Frame) => void,private readonly validateRaw?: (frame:Frame,raw:Uint8Array)=>void,private readonly allowRulesAuthoring=false) {}
  feed(chunk: Buffer) {
    let offset = 0;
    while (offset < chunk.length) {
      if (!this.payload) {
        const take = Math.min(4 - this.headerUsed, chunk.length - offset);
        chunk.copy(this.header, this.headerUsed, offset, offset + take);
        this.headerUsed += take; offset += take;
        if (this.headerUsed < 4) continue;
        const n = this.header.readUInt32BE(0);
        demand(n > 0 && n <= MAX_FRAME, 'RPC frame exceeds limit');
        this.payload = Buffer.allocUnsafe(n); this.used = 0;
      }
      const take = Math.min(this.payload.length - this.used, chunk.length - offset);
      chunk.copy(this.payload, this.used, offset, offset + take);
      offset += take; this.used += take;
      if (this.used === this.payload.length) {
        const payload = this.payload;
        this.payload = undefined; this.headerUsed = 0; this.used = 0;
        verifyEnvelope(payload);
        const frame = fromBinary(FrameSchema, payload);
        demand(frame.direction.case !== undefined, 'Missing RPC direction');
        // Only the dedicated explicitly reviewed native client admits these
        // new authority capabilities. Every existing decoder remains denied.
        if(frame.direction.case==='applicationResponse'&&frame.direction.value.result.case==='capabilities'&&!this.allowRulesAuthoring){
          const c=frame.direction.value.result.value;
          demand(!c.nativeOwnerRulesWrite&&!c.nativeReviewCancellation,'Unexpected native Rules authoring capability');
        }
        this.validateRaw?.(frame,payload);
        this.onFrame(frame);
      }
    }
  }
  finish() { demand(!this.payload && !this.headerUsed, 'Truncated RPC stream'); }
}
/** Canonicalize only owner-chosen paths; no discovery, PATH, extension settings or workspace config. */
export async function canonicalScope(scope: Scope): Promise<Scope> {
  const clean = async (p: string, kind: 'file' | 'directory') => {
    demand(path.isAbsolute(p) && !/[\u0000-\u001f\u007f]/.test(p), 'Choose an absolute local path');
    const actual = await realpath(p);
    const info = await stat(actual);
    demand(kind === 'file' ? info.isFile() : info.isDirectory(), 'Invalid selected path');
    return actual;
  };
  const executable = await clean(scope.executable, 'file');
  demand(path.basename(executable).toLowerCase() === (process.platform === 'win32' ? 'litshopd.exe' : 'litshopd'), 'Choose the native Litshop daemon executable');
  demand(scope.metadataWrites===undefined||scope.metadataWrites===true, "Invalid metadata writer opt-in");
  demand(!scope.progressArchiveBase||!!scope.researchBase,'Choose a research root before its separately reviewed archive');
  demand(!scope.independentChatWorkspaceBase||!!scope.independentChatRoot,'Choose the standalone catalog first');
  demand(!scope.independentChatRoot||!scope.metadataWrites,'Standalone owner mode is separate from metadata writes');
  return { executable, library: await clean(scope.library,'directory'), researchBase: scope.researchBase ? await clean(scope.researchBase,'directory') : undefined, ...(scope.progressArchiveBase?{progressArchiveBase:await clean(scope.progressArchiveBase,'directory')}:{}), ...(scope.independentChatRoot?{independentChatRoot:await clean(scope.independentChatRoot,'directory')}:{}), ...(scope.independentChatWorkspaceBase?{independentChatWorkspaceBase:await clean(scope.independentChatWorkspaceBase,'directory')}:{}), ...(scope.metadataWrites===true?{metadataWrites:true as const}:{}) };
}
const canonicalUuid=(s:string)=>/^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/.test(s);
const digest=(s:string)=>/^[0-9a-f]{64}$/.test(s);
const opaque=(s:string)=>s.length>0&&s.length<=128&&!/[\u0000-\u001f\u007f]/.test(s);
const wireEqual=(a:EditableMetadata,b:EditableMetadata)=>Buffer.from(toBinary(EditableMetadataSchema,a)).equals(Buffer.from(toBinary(EditableMetadataSchema,b)));
export const metadataCopy=(m:MetadataInput):EditableMetadata=>fromBinary(EditableMetadataSchema,toBinary(EditableMetadataSchema,create(EditableMetadataSchema,m)),{readUnknownFields:false});
function validateReceipt(r:MutationReceipt,operation?:string,sha?:string){
  demand(canonicalUuid(r.operationId)&&digest(r.reviewSha256)&&(!operation||r.operationId===operation)&&(!sha||r.reviewSha256===sha),'Invalid mutation receipt identity');
  demand([MutationDisposition.COMMITTED,MutationDisposition.ALREADY_COMMITTED,MutationDisposition.AUTHORITY_PROJECTION_PENDING,MutationDisposition.OBSERVED_EQUIVALENT,MutationDisposition.IN_DOUBT].includes(r.disposition),'Invalid mutation disposition');
  if(r.item) demand(canonicalUuid(r.item.id)&&r.item.revision>0n,'Invalid committed revision');
  if(r.disposition===MutationDisposition.COMMITTED||r.disposition===MutationDisposition.ALREADY_COMMITTED) demand(r.item,'Verified receipt missing committed item');
  return r;
}
/** Immutable operation receipt shape is created before owner review, never on retry. */
export function createOperation(after:MetadataInput):MutationOperation{
  return {kind:'create',operationId:randomUUID(),after:metadataCopy(after)};
}
export function editOperation(detail:ItemDetail,after:MetadataInput):MutationOperation{
  demand(detail.summary&&canonicalUuid(detail.summary.id)&&detail.summary.revision>0n&&detail.editable&&digest(detail.manifestSha256),'Item has no reviewed editable manifest');
  return {kind:'edit',operationId:randomUUID(),detail:{...detail,summary:{...detail.summary},editable:metadataCopy(detail.editable)},after:metadataCopy(after)};
}
/** Canonical native proposal digest (owner session deliberately empty).
 * Kept separate from the local ledger's domain-separated request fingerprint. */
export function canonicalRecoveryProposalDigest(op:MutationOperation):string{
  const original=originalProposal(op,'');
  return createHash('sha256').update('litshop-metadata-rpc-v1\0').update(toBinary(ReviewMetadataMutationSchema,original)).digest('hex');
}
function originalProposal(op:MutationOperation,ownerSession:string){
  demand(canonicalUuid(op.operationId),'Invalid original operation ID');
  const after=metadataCopy(op.after);
  const operation=op.kind==='create'?{case:'create' as const,value:{after}}:(()=>{
    const d=op.detail;
    demand(d.summary&&canonicalUuid(d.summary.id)&&d.summary.revision>0n&&digest(d.manifestSha256),'Original edit identity is incomplete');
    return {case:'edit' as const,value:{itemId:d.summary.id,expectedRevision:d.summary.revision,expectedManifestSha256:d.manifestSha256,after}};
  })();
  return create(ReviewMetadataMutationSchema,{ownerSession,operationId:op.operationId,operation});
}
function recoveryRequest(target:RecoveryTarget,ownerSession:string):InspectMetadataRecovery{
  demand(canonicalUuid(target.operationId)&&digest(target.reviewSha256),'Invalid recovery operation identity');
  if(target.original){
    demand(target.original.operationId===target.operationId&&canonicalRecoveryProposalDigest(target.original)===target.reviewSha256,'Re-entered original proposal does not match reviewed digest');
  }
  return create(InspectMetadataRecoverySchema,{ownerSession,operationId:target.operationId,expectedReviewSha256:target.reviewSha256,original:target.original?originalProposal(target.original,ownerSession):undefined});
}
function validateRecoveryStatus(status:RecoveryStatus,target:RecoveryTarget){
  demand(status.operationId===target.operationId&&status.reviewSha256===target.reviewSha256&&digest(status.stateSha256),'Recovery status does not match retained operation');
  demand([RecoveryState.NO_JOURNAL,RecoveryState.PENDING,RecoveryState.OBSERVED_EQUIVALENT,RecoveryState.AUTHORITY_PROJECTION_PENDING,RecoveryState.COMMITTED,RecoveryState.ABORTED,RecoveryState.CONFLICT].includes(status.state),'Unknown recovery state');
  demand([RecoveryAction.NONE,RecoveryAction.RESUME_CREATE,RecoveryAction.RECONCILE_CREATED_PROJECTION,RecoveryAction.RESUME_EDIT,RecoveryAction.ACKNOWLEDGE_EQUIVALENT_EDIT,RecoveryAction.FINALIZE_EDIT_RECEIPT].includes(status.action),'Unknown recovery action');
  if(status.requiresOriginalProposal||[RecoveryState.NO_JOURNAL,RecoveryState.ABORTED,RecoveryState.CONFLICT].includes(status.state))demand(status.action===RecoveryAction.NONE,'Unverified recovery action');
  if(status.action!==RecoveryAction.NONE)demand(status.after,'Action is missing exact metadata proposal');
  if(status.plannedItemId)demand(canonicalUuid(status.plannedItemId),'Invalid planned item');
  if(status.currentItem)demand(canonicalUuid(status.currentItem.id)&&status.currentItem.revision>0n&&digest(status.currentManifestSha256),'Invalid verified current item');
  if(status.current)demand(status.currentItem&&digest(status.currentManifestSha256),'Unbound current metadata');
  if(status.currentManifestSha256)demand(digest(status.currentManifestSha256),'Invalid current manifest digest');
  if(status.nativeJournalSha256)demand(digest(status.nativeJournalSha256),'Invalid native journal digest');
  if(status.nativePlanSha256)demand(digest(status.nativePlanSha256),'Invalid native plan digest');
  if(status.existing)validateReceipt(status.existing,target.operationId,target.reviewSha256);
  return status;
}
const exactBytes=(a:Uint8Array,b:Uint8Array)=>Buffer.from(a).equals(Buffer.from(b));
function validateProgressEventsPage(page:ResearchProgressEventsPage,scopeWire:Uint8Array,after:bigint,high:bigint,limit:number,includeCoordinator:boolean){
  demand(page.scope&&page.includeCoordinatorEvents===includeCoordinator&&exactBytes(scopeWire,toBinary(ResearchProgressScopeSchema,page.scope))&&page.afterSequence===after&&page.highWaterSequence===high&&page.discardedThrough>=0n&&page.discardedThrough<=high&&page.historyGap===(after<page.discardedThrough)&&page.events.length<=limit,'Invalid research progress event scope/watermark');
  let prior=after>page.discardedThrough?after:page.discardedThrough;
  const K=ResearchProgressEventKind;
  for(const row of page.events){
    const kind=row.kind;
    demand(row.sequence>prior&&row.sequence<=high&&row.timeMs>0n&&row.timeMs<=MAX_ID,'Invalid research progress event identity');
    prior=row.sequence;
    const main=[K.COORDINATOR_RESERVED,K.COORDINATOR_ACTIVATED,K.COORDINATOR_TITLE,K.COORDINATOR_SUMMARY,K.COORDINATOR_TODO_ADDED,K.COORDINATOR_TODO_STATUS,K.COORDINATOR_DELEGATED,K.COORDINATOR_CLOSED,K.COORDINATOR_RECOVERED].includes(kind);
    if(main){
      const todo=[K.COORDINATOR_TODO_ADDED,K.COORDINATOR_TODO_STATUS].includes(kind);
      const delegate=kind===K.COORDINATOR_DELEGATED;
      demand(includeCoordinator&&row.taskId===''&&row.coordinatorConversationId!==undefined&&canonicalUuid(row.coordinatorConversationId)
        &&row.attemptId===undefined&&row.parentTaskId===undefined&&row.parentAttemptId===undefined&&row.taskStatus===undefined
        &&(row.childTaskId!==undefined)===delegate&&(!delegate||canonicalUuid(row.childTaskId!)&&row.childTaskId!==row.coordinatorConversationId)
        &&(row.todoId!==undefined)===todo&&(row.todoStatus!==undefined)===todo&&(!todo||canonicalUuid(row.todoId!)&&[ResearchTodoStatus.PENDING,ResearchTodoStatus.RUNNING,ResearchTodoStatus.DONE,ResearchTodoStatus.INVALIDATED].includes(row.todoStatus!))
        &&(row.coordinatorOwner!==undefined)===(kind===K.COORDINATOR_TODO_STATUS)&&(kind!==K.COORDINATOR_TODO_ADDED||row.todoStatus===ResearchTodoStatus.PENDING),'Malformed structural Coordinator event');
      continue;
    }
    demand(canonicalUuid(row.taskId)&&row.coordinatorConversationId===undefined&&row.childTaskId===undefined&&row.coordinatorOwner===undefined,'Invalid child event identity');
    for(const id of [row.attemptId,row.parentTaskId,row.parentAttemptId,row.todoId])demand(id===undefined||canonicalUuid(id),'Invalid event target');
    const delegated=kind===K.TASK_DELEGATED,todo=[K.TODO_ADDED,K.TODO_STATUS,K.TODO_RENAMED].includes(kind);
    const attempt=[K.TASK_CLAIMED,K.TASK_RUNNING,K.TASK_FINISHED,K.TASK_RECOVERED,K.LIFECYCLE].includes(kind);
    const taskStatus=[K.TASK_ADDED,K.TASK_DELEGATED,K.TASK_CLAIMED,K.TASK_RUNNING,K.TASK_FINISHED,K.TASK_INVALIDATED,K.TASK_RETRIED,K.TASK_RECOVERED].includes(kind);
    demand([K.TASK_ADDED,K.TASK_DELEGATED,K.TASK_ASSIGNED,K.TASK_CLAIMED,K.TASK_RUNNING,K.TASK_FINISHED,K.TASK_CANCEL_REQUESTED,K.TASK_INVALIDATED,K.TASK_RETRIED,K.TASK_RECOVERED,K.TODO_ADDED,K.TODO_STATUS,K.TODO_RENAMED,K.LIFECYCLE].includes(kind)
      &&(row.parentTaskId!==undefined)===delegated&&(row.parentAttemptId!==undefined)===delegated&&(!delegated||row.parentTaskId!==row.taskId)
      &&(row.todoId!==undefined)===todo&&(!attempt||row.attemptId!==undefined)&&(attempt||todo||row.attemptId===undefined)
      &&(row.taskStatus!==undefined)===taskStatus&&(row.todoStatus!==undefined)===[K.TODO_ADDED,K.TODO_STATUS].includes(kind),'Malformed structural research event');
    if(row.taskStatus!==undefined){
      demand([ResearchTaskStatus.PENDING,ResearchTaskStatus.CLAIMED,ResearchTaskStatus.RUNNING,ResearchTaskStatus.SUCCEEDED,ResearchTaskStatus.FAILED,ResearchTaskStatus.CANCELLED,ResearchTaskStatus.INTERRUPTED,ResearchTaskStatus.INVALIDATED].includes(row.taskStatus),'Unknown task event status');
      if(kind===K.TASK_ADDED||kind===K.TASK_DELEGATED||kind===K.TASK_RETRIED)demand(row.taskStatus===ResearchTaskStatus.PENDING,'Invalid creation/retry status');
      if(kind===K.TASK_CLAIMED)demand(row.taskStatus===ResearchTaskStatus.CLAIMED,'Invalid claim status');
      if(kind===K.TASK_RUNNING)demand(row.taskStatus===ResearchTaskStatus.RUNNING,'Invalid start status');
      if(kind===K.TASK_INVALIDATED)demand(row.taskStatus===ResearchTaskStatus.INVALIDATED,'Invalid invalidation status');
      if(kind===K.TASK_RECOVERED)demand(row.taskStatus===ResearchTaskStatus.INTERRUPTED,'Invalid recovery status');
      if(kind===K.TASK_FINISHED)demand([ResearchTaskStatus.SUCCEEDED,ResearchTaskStatus.FAILED,ResearchTaskStatus.CANCELLED,ResearchTaskStatus.INTERRUPTED].includes(row.taskStatus),'Invalid terminal event');
    }
    if(row.todoStatus!==undefined){
      demand([ResearchTodoStatus.PENDING,ResearchTodoStatus.RUNNING,ResearchTodoStatus.DONE,ResearchTodoStatus.INVALIDATED].includes(row.todoStatus),'Unknown TODO status');
      if(kind===K.TODO_ADDED)demand(row.todoStatus===ResearchTodoStatus.PENDING,'Invalid TODO creation status');
    }
  }
  demand(page.nextAfterSequence===undefined||page.events.length===limit&&page.nextAfterSequence===prior&&prior<high,'Invalid progress event continuation');
}

function validateProgressHeader(header:ResearchProgressHeader,project:ResearchSummary){
  const scope=header.scope;
  demand(scope&&canonicalUuid(scope.viewId)&&scope.projectId===project.id&&scope.projectGeneration===project.generation,'Research progress scope differs from selected project');
  demand(header.scheduleInitialized?scope.scheduleRevision!==undefined&&!!scope.scheduleSha256&&digest(scope.scheduleSha256):scope.scheduleRevision===undefined&&scope.scheduleSha256===undefined,'Research schedule fence invalid');
  demand(header.taskProgress&&header.todoProgress&&header.taskProgress.done<=header.taskProgress.total&&header.todoProgress.done<=header.todoProgress.total&&header.taskProgress.total<=header.totalTasks&&header.todoProgress.total<=header.totalTodos,'Research progress counts invalid');
  if(!header.scheduleInitialized)demand(header.totalTasks===0&&header.totalTodos===0&&header.totalAttempts===0,'Uninitialized schedule cannot have retained rows');
  // This capability has no transcript or agent runtime; never trust a future
  // claim as permission to load or fabricate unsupported data.
  demand(!header.transcriptTextAvailable,'Unexpected transcript capability on read-only progress protocol');
}
// CUSTOM remains a recognized historical wire role, never a selectable
// research role or Coordinator target. Reject absent/unknown numeric roles
// whenever an explicit role receipt is present.
const knownResearchRole=(r:ResearchRole)=>[ResearchRole.COORDINATOR,ResearchRole.EXECUTOR,ResearchRole.VERIFIER,ResearchRole.WRITER,ResearchRole.REVIEWER,ResearchRole.CUSTOM,ResearchRole.RESEARCHER].includes(r);
function validateProgressPage(page:ResearchProgressPage,header:ResearchProgressHeader,scopeWire:Uint8Array,selection:ResearchProgressSelection,offset:number,limit:number){
  demand(page.scope&&exactBytes(scopeWire,toBinary(ResearchProgressScopeSchema,page.scope))&&page.rows.case===selection.kind.case,'Research progress response scope or selection changed');
  const rows=page.rows.value?.rows;
  demand(rows&&rows.length<=limit&&offset+rows.length<=page.total,'Invalid bounded research progress page');
  if(selection.kind.case==='tasks'){
    demand(page.total===header.totalTasks,'Task total differs from reviewed header');
    for(const row of page.rows.case==='tasks'?page.rows.value.rows:[]){
      demand(canonicalUuid(row.id)&&row.revision>0n&&row.todoProgress&&row.todoProgress.done<=row.todoProgress.total,'Invalid task projection');
      demand([ResearchTaskStatus.PENDING,ResearchTaskStatus.CLAIMED,ResearchTaskStatus.RUNNING,ResearchTaskStatus.SUCCEEDED,ResearchTaskStatus.FAILED,ResearchTaskStatus.CANCELLED,ResearchTaskStatus.INTERRUPTED,ResearchTaskStatus.INVALIDATED].includes(row.status),'Invalid task status');
      if(row.parentId!==undefined)demand(canonicalUuid(row.parentId),'Invalid task parent');
      if(row.activeRun!==undefined)demand(canonicalUuid(row.activeRun),'Invalid active attempt');
      demand((!row.assignedRole||knownResearchRole(row.assignedRole.role))&&(!row.actualAttemptAgent?.role||knownResearchRole(row.actualAttemptAgent.role.role)),'Unknown research role');
      demand(row.permanentTitle===undefined||validPermanentTaskTitle(row.permanentTitle),'Invalid permanent task title');
    }
  }
  if(selection.kind.case==='todos'){
    const task=selection.kind.value.taskId;
    demand(task?page.total<=header.totalTodos:page.total===header.totalTodos,'Progress TODO total differs from reviewed header');
    for(const row of page.rows.case==='todos'?page.rows.value.rows:[]){
      demand(canonicalUuid(row.id)&&canonicalUuid(row.taskId)&&(!task||row.taskId===task)&&row.revision>0n,'Invalid TODO projection');
      demand([ResearchTodoStatus.PENDING,ResearchTodoStatus.RUNNING,ResearchTodoStatus.DONE,ResearchTodoStatus.INVALIDATED].includes(row.status),'Invalid TODO status');
    }
  }
  if(selection.kind.case==='attempts'){
    const task=selection.kind.value.taskId;
    demand(page.total<=header.totalAttempts,'Attempt total differs from reviewed header');
    for(const row of page.rows.case==='attempts'?page.rows.value.rows:[])demand(row.taskId===task&&canonicalUuid(row.attemptId)&&row.claimRevision>0n&&(!row.actualAgent?.role||knownResearchRole(row.actualAgent.role.role)),'Invalid attempt projection');
  }
  if(page.next){
    demand(page.next.viewId===header.scope!.viewId&&page.next.selection&&exactBytes(toBinary(ResearchProgressSelectionSchema,selection),toBinary(ResearchProgressSelectionSchema,page.next.selection))&&page.next.nextOffset===offset+rows.length&&page.next.nextOffset>offset&&page.next.nextOffset<page.total,'Invalid research progress cursor');
  }else demand(offset+rows.length===page.total,'Research progress page ended before declared total');
}
/** Exact typed frozen-graph route. Source epoch is owner-local transport
 * evidence; the presentation adapter never emits it to the WebView. */
function validSignalRoute(r:ResearchHandoffRow){const q=r.route,a=r.source,b=r.target,port=(v:string)=>/^[a-z][a-z0-9_]{0,63}$/.test(v);if(!q||!a||!b)return false;const kind=({1:ResearchHandoffKind.EXPERIMENT_PLAN,2:ResearchHandoffKind.RESULT,3:ResearchHandoffKind.VERIFICATION,4:ResearchHandoffKind.EVIDENCE,5:ResearchHandoffKind.VERIFICATION,6:ResearchHandoffKind.VERIFICATION,7:ResearchHandoffKind.VERIFICATION} as const)[q.schemaKind as 1|2|3|4|5|6|7];return kind===r.kind&&port(q.outputPort)&&port(q.inputSlot)&&q.graphRevision>0n&&q.schemaVersion===1&&q.sourceTurn>0n&&(q.originProtocol===1||q.originProtocol===2)&&canonicalUuid(q.sourceSessionEpoch)&&canonicalUuid(a.participantId)&&canonicalUuid(b.participantId)&&a.participantId!==b.participantId&&a.kind===ResearchHandoffEndpointKind.TASK&&b.kind===ResearchHandoffEndpointKind.TASK&&a.revision>0n&&b.revision>0n&&a.attemptId!==undefined&&canonicalUuid(a.attemptId)&&a.sessionEpoch===undefined&&b.attemptId===undefined&&b.sessionEpoch===undefined}
export class ApplicationClient {
  private current?: { id: bigint; resolve: (v: Result) => void; reject: (e: Error) => void; timer: NodeJS.Timeout };
  private nextId = 1n;
  private lastHostId = 0n;
  private reverseCount = 0;
  private queue: Promise<unknown> = Promise.resolve();
  private queued = 0;
  private closed = false;
  private closing?: Promise<void>;
  private readonly exited: Promise<void>;
  private caps?: Capabilities;
  private writerSession?:string;
  private pendingReview?:{reviewId:string;sha:string;operationId:string;review:MutationReview;wire:Uint8Array};
  private mutationBusy=false;
  private recoveryInspection?:{request:Uint8Array;status:RecoveryStatus;wire:Uint8Array};
  private pendingRecovery?:{review:RecoveryReview;wire:Uint8Array;recoveryId:string;stateSha256:string;operationId:string;reviewSha256:string};
  private eventCursor?:EventCursor;
  private progressViews=new Map<string,{header:ResearchProgressHeader;headerWire:Uint8Array;scope:ResearchProgressScope;scopeWire:Uint8Array;busy:boolean;issued:Map<string,Uint8Array>;main?:{conversationId:string;revision:bigint};historyNext?:Uint8Array;attempts:Map<string,bigint>;taskHistory?:{taskId:string;attemptId:string;claimRevision:bigint;next?:Uint8Array;epoch?:string}}>();
  private progressOpening=0;
  private constructor(private readonly child: ChildProcessWithoutNullStreams, private readonly host: HostProbe, private readonly timeout: number) {
    this.exited = new Promise(resolve => child.once('close', () => resolve()));
    const decoder = new FrameDecoder(frame => this.receive(frame));
    child.stdout.on('data', (data: Buffer) => {
      if (this.closed) return;
      try { decoder.feed(data); } catch { this.fail(new RpcProblem('Invalid application RPC frame')); }
    });
    child.stdout.once('end', () => {
      if (this.closed) return;
      try { decoder.finish(); } catch { this.fail(new RpcProblem('Truncated application RPC stream')); return; }
      this.fail(new RpcProblem('Application daemon disconnected'));
    });
    child.stderr.resume(); // Never display daemon stderr, paths or inherited secrets.
    child.on('error', () => this.fail(new RpcProblem('Could not start application daemon')));
    child.stdin.on('error', () => this.fail(new RpcProblem('Application RPC write failed')));
    child.once('close', () => this.fail(new RpcProblem('Application daemon exited')));
  }
  static async connect(approved: Scope, host: HostProbe, signal?: AbortSignal, timeout = 20000): Promise<ApplicationClient> {
    demand(timeout > 0 && timeout <= 120000, 'Invalid RPC deadline');
    demand(!signal?.aborted, 'Connection canceled');
    const scope = await canonicalScope(approved);
    demand(JSON.stringify(scope) === JSON.stringify(approved), 'Selected path changed; review and reconnect');
    demand(!signal?.aborted, 'Connection canceled');
    const env: NodeJS.ProcessEnv = {};
    for (const key of ['SystemRoot','WINDIR','TEMP','TMP','LANG','LC_ALL']) {
      const value = process.env[key]; if (value !== undefined) env[key] = value;
    }
    const argv = ['--library',scope.library];
    if (scope.researchBase) argv.push('--research-base',scope.researchBase);
    if(scope.progressArchiveBase)argv.push('--research-progress-archive-base',scope.progressArchiveBase);
    if(scope.independentChatRoot)argv.push('--independent-chat-root',scope.independentChatRoot);
    if(scope.independentChatWorkspaceBase)argv.push('--independent-chat-workspace-base',scope.independentChatWorkspaceBase);
    if(scope.metadataWrites===true)argv.push('--metadata-writes','allow');
    const child = spawn(scope.executable,argv,{cwd:path.dirname(scope.executable),env,stdio:['pipe','pipe','pipe'],shell:false,windowsHide:true});
    const client = new ApplicationClient(child,host,timeout);
    try {
      const r = await client.exchange({case:'initialize',value:{protocolVersion:1,clientName:'litshop-vscode',host:{previewCapability:true,independentChatOwner:!!scope.independentChatRoot}}}, signal);
      demand(r.case === 'capabilities', 'Expected application capabilities');
      const c = r.value;
      demand(c.protocolVersion === 1 && c.libraryRead && !c.eventSubscription && !c.workspaceBridge && !c.agentRuntimeBridge && c.maxFrameBytes === MAX_FRAME && c.maxPage === 64, 'Unsupported application daemon capabilities');
      demand(scope.metadataWrites===true ? c.mutation && c.committedEventPoll && opaque(c.ownerSession) : !c.mutation && !c.committedEventPoll && !c.ownerSession && !c.metadataRecovery, 'Writer capability differs from exact owner-reviewed connection');
      demand(!c.agentSettingsOwner&&!c.agentSettingsSession&&!c.agentRoleReview,'Owner settings unavailable on ordinary connection');
      demand(!c.nativeResidentOriginalSelection&&!c.nativeResidentVerification&&!c.nativeGraphControl&&!c.nativeOwnerRulesRead&&!c.nativeTaskReplacement&&!c.nativeResearchOwner&&!c.nativeResearchSession&&!c.independentAgentRuntime&&!c.independentAgentSession&&!c.nativeIndependentAgentOwner&&!c.nativeIndependentAgentSession&&!c.nativeIndependentAgentAuth,"Unexpected standalone ACP runtime");
      demand(c.independentChatRead===!!scope.independentChatRoot&&c.independentChatCreate===!!scope.independentChatWorkspaceBase&&(c.independentChatRead?canonicalUuid(c.independentChatSession):!c.independentChatSession),'Unexpected standalone catalog scope');
      demand(!c.inboundMcpOwner&&!c.inboundMcpSession,'Inbound MCP owner unavailable on ordinary connection');
      demand(!c.syntheticAgentRuntime&&!c.syntheticAgentSession,'Synthetic ACP acceptance unavailable on ordinary connection');
      demand(!c.researchCoordinatorHistory||!!scope.progressArchiveBase&&c.researchCoordinatorProgress,'Unexpected Coordinator archive capability');
      demand(!c.researchHandoffHistory||c.researchProgress,'Unexpected handoff history scope');
      demand(!c.researchEvidence||c.researchProgress,'Unexpected research evidence scope');
      demand(!c.researchBoardSignals||c.researchProgress&&c.researchHandoffHistory,'Unexpected board signal scope');
      demand(!c.researchTaskHistory||!!scope.progressArchiveBase&&c.researchProgress,'Unexpected task archive capability');
      demand((!c.researchProgressEvents||c.researchProgress)&&(!c.researchCoordinatorProgress||c.researchProgress)&&(!c.researchProgressCoordinatorEvents||c.researchProgressEvents&&c.researchCoordinatorProgress),'Unsupported research progress event capability');
      demand(c.researchProgress?c.researchRead&&!!scope.researchBase&&canonicalUuid(c.researchProgressSession)&&c.researchProgressMaxViews>0&&c.researchProgressMaxViews<=2&&c.researchProgressMaxPage>0&&c.researchProgressMaxPage<=32&&c.researchProgressIdleMs>0&&c.researchProgressIdleMs<=300000:!c.researchProgressSession&&!c.researchProgressMaxViews&&!c.researchProgressMaxPage&&!c.researchProgressIdleMs,'Unsupported research progress capability');
      client.caps = c;client.writerSession=scope.metadataWrites===true?c.ownerSession:undefined;
      return client;
    } catch (error) { await client.dispose(); throw error; }
  }
  get capabilities() { demand(this.caps, 'RPC is not initialized'); return this.caps; }
  get isClosed() { return this.closed; }
  get canWrite(){return !this.closed&&!!this.writerSession&&!!this.caps?.mutation;}
  get canRecover(){return this.canWrite&&!!this.caps?.metadataRecovery;}
  get canReadProgress(){return !this.closed&&!!this.caps?.researchProgress;}
  get canReadCoordinatorProgress(){return this.canReadProgress&&!!this.caps?.researchCoordinatorProgress;}
  get canReadHandoffHistory(){return this.canReadProgress&&!!this.caps?.researchHandoffHistory;}
  get canReadResearchEvidence(){return this.canReadProgress&&!!this.caps?.researchEvidence;}
  get canReadBoardSignals(){return this.canReadHandoffHistory&&!!this.caps?.researchBoardSignals;}
  get canReadTaskHistory(){return this.canReadProgress&&!!this.caps?.researchTaskHistory;}
  get canReadCoordinatorHistory(){return this.canReadCoordinatorProgress&&!!this.caps?.researchCoordinatorHistory;}
  get canReadCoordinatorEvents(){return this.canReadProgressEvents&&this.canReadCoordinatorProgress&&!!this.caps?.researchProgressCoordinatorEvents;}
  get canReadProgressEvents(){return this.canReadProgress&&!!this.caps?.researchProgressEvents;}
  onClose(callback: () => void) { void this.exited.then(callback); }
  async list(after?: ItemCursor, signal?: AbortSignal) {
    const r = await this.request({case:'listLibrary',value:{limit:64,after}},signal);
    return this.expected(r,'itemPage');
  }
  get canReadSealedResults(){return !this.closed&&!!this.caps?.libraryRead&&!!this.caps?.sealedResearchResultList;}
  async sealedResults(after?:SealedResultCursor,signal?:AbortSignal){
    demand(this.canReadSealedResults,'Sealed result library root unavailable');
    const r=await this.request({case:'listSealedResearchResults',value:{candidateLimit:RESULT_CANDIDATE_LIMIT,after}},signal);
    const page=this.expected(r,'sealedResearchResultsPage');
    demand(validSealedResultPage(page,after),'Invalid sealed result page');return page;
  }
  async search(query: string, after?: ItemCursor, signal?: AbortSignal) {
    const r = await this.request({case:'searchLibrary',value:{query,limit:64,after}},signal);
    return this.expected(r,'itemPage');
  }
  async get(id:string, signal?:AbortSignal) {
    const r = await this.request({case:'getItem',value:{id}},signal); const detail=this.expected(r,'itemDetail');if(detail.verification){demand(detail.summary?.id===id,'Verification item changed');projectVerification(detail.verification,detail.summary!.revision,true);}if(detail.researchResult){demand(detail.summary?.id===id,'Sealed result item changed');projectResearchResult(detail);}return detail;
  }
  async studies(after?:string, signal?:AbortSignal) {
    demand(this.capabilities.researchRead,'No reviewed research root');
    const r = await this.request({case:'listResearch',value:{limit:64,after:after === undefined ? undefined : {value:after}}},signal);
    return this.expected(r,'researchPage');
  }
  get canReadIndependentChats(){return !this.closed&&!!this.caps?.independentChatRead;}
  get canCreateIndependentChat(){return this.canReadIndependentChats&&!!this.caps?.independentChatCreate;}
  private independentSummary(s:IndependentChatSummary){
    demand(canonicalUuid(s.chatId)&&s.chatId!=='00000000-0000-0000-0000-000000000000'&&s.revision>0n&&s.title.length<=4096&&s.messageCount<=8192&&
      [IndependentWorkspaceState.READY,IndependentWorkspaceState.UNAVAILABLE].includes(s.workspaceState),'Invalid standalone conversation summary');
    return s;
  }
  async independentChats(before?:bigint,signal?:AbortSignal){
    demand(this.canReadIndependentChats,'No reviewed standalone catalog');
    const ownerSession=this.capabilities.independentChatSession;
    const page=this.expected(await this.request({case:'listIndependentChats',value:{ownerSession,before,limit:32}},signal),'independentChatPage');
    demand(page.chats.length<=32&&new Set(page.chats.map(r=>this.independentSummary(r).chatId)).size===page.chats.length&&(!page.nextBefore||page.nextBefore>0n&&(!before||page.nextBefore<before)),'Invalid independent chat page');
    return page;
  }
  async readIndependentChat(row:IndependentChatSummary,cursor?:Pick<IndependentChatCursor,'messageIndex'|'byteOffset'>,signal?:AbortSignal){
    demand(this.canReadIndependentChats,'No reviewed standalone catalog');this.independentSummary(row);
    const ownerSession=this.capabilities.independentChatSession;
    const page=this.expected(await this.request({case:'readIndependentChat',value:{ownerSession,chatId:row.chatId,expectedRevision:row.revision,cursor,limit:32}},signal),'independentChatHistory');
    const s=page.summary;demand(s&&this.independentSummary(s).chatId===row.chatId&&s.revision===row.revision&&s.messageCount===row.messageCount&&s.title===row.title&&page.chunks.length<=32,'Standalone conversation revision changed');
    let index=cursor?.messageIndex??0,offset=cursor?.byteOffset??0,total=0;
    for(const c of page.chunks){
      const size=Buffer.byteLength(c.text);
      demand(c.messageIndex===index&&c.byteOffset===offset&&index<s.messageCount&&size<=32*1024&&Boolean(size||c.messageComplete),'Invalid standalone message chunk');
      total+=size;demand(total<=224*1024,'Standalone message page too large');
      if(c.messageComplete){index++;offset=0;}else offset+=size;
    }
    demand(page.next?page.chunks.length>0&&page.next.messageIndex===index&&page.next.byteOffset===offset&&index<s.messageCount:index===s.messageCount&&offset===0,'Invalid standalone message cursor');
    return page;
  }
  async createIndependentChat(chatId:string,signal?:AbortSignal){
    demand(this.canCreateIndependentChat&&canonicalUuid(chatId),'Standalone creation not authorized');
    const ownerSession=this.capabilities.independentChatSession;
    const row=this.independentSummary(this.expected(await this.request({case:'createIndependentChat',value:{ownerSession,chatId}},signal),'independentChatCreated'));
    demand(row.chatId===chatId&&row.workspaceState===IndependentWorkspaceState.READY,'Standalone creation receipt differs');
    return row;
  }
  private requireWriter(){demand(this.canWrite&&this.writerSession,'Metadata writer not authorized');return this.writerSession;}
  /** Review only; no implicit write or retry. Keep the authoritative exact response token private. */
  async review(operation:MutationOperation):Promise<MutationReview>{
    const ownerSession=this.requireWriter();
    demand(!this.pendingReview&&!this.pendingRecovery&&!this.mutationBusy&&canonicalUuid(operation.operationId),'Resolve current review first');
    const after=metadataCopy(operation.after), operationId=operation.operationId;
    const op=operation.kind==='create'?{case:'create' as const,value:{after}}:(()=>{
      const d=operation.detail;
      demand(d.summary&&canonicalUuid(d.summary.id)&&d.summary.revision>0n&&d.editable&&digest(d.manifestSha256),'Item has no reviewed editable manifest');
      return {case:'edit' as const,value:{itemId:d.summary.id,expectedRevision:d.summary.revision,expectedManifestSha256:d.manifestSha256,after}};
    })();
    // Snapshot expected before and fence before awaiting any daemon calls.
    const before=operation.kind==='edit'?metadataCopy(operation.detail.editable!):undefined;
    this.mutationBusy=true;
    try{
      const r=this.expected(await this.request({case:'reviewMetadata',value:{ownerSession,operationId,operation:op}}),'mutationReview');
      demand(r.operationId===operationId&&digest(r.reviewSha256),'Review identity mismatch');
      if(r.existing){
        demand(!r.reviewId,'Terminal receipt must not carry a live review');
        validateReceipt(r.existing,operationId,r.reviewSha256);return r;
      }
      demand(opaque(r.reviewId)&&r.after&&wireEqual(r.after,after),'Reviewed metadata differs from submitted metadata');
      if(op.case==='edit'){
        demand(r.before&&before&&wireEqual(r.before,before)&&r.itemId===op.value.itemId&&r.expectedRevision===op.value.expectedRevision&&r.expectedManifestSha256===op.value.expectedManifestSha256,'Reviewed item changed; refresh before editing');
      }else{demand(!r.before&&!r.itemId&&r.expectedRevision===0n&&!r.expectedManifestSha256,'Unexpected creation identity');}
      this.pendingReview={reviewId:r.reviewId,sha:r.reviewSha256,operationId,review:r,wire:toBinary(MutationReviewSchema,r)};
      return r;
    }catch(e){if(!(e instanceof RpcProblem&&e.code!==undefined))await this.dispose();throw e;}finally{this.mutationBusy=false;}
  }
  /** The only path that writes. The very review object presented to the owner must be passed explicitly. */
  async commit(review:MutationReview):Promise<MutationReceipt>{
    const ownerSession=this.requireWriter(), pending=this.pendingReview;
    demand(pending&&pending.review===review&&!this.mutationBusy&&review.reviewId===pending.reviewId&&review.reviewSha256===pending.sha&&review.operationId===pending.operationId&&Buffer.from(toBinary(MutationReviewSchema,review)).equals(Buffer.from(pending.wire)),'No matching owner review to commit');
    // Consume before transport; uncertain results are never auto replayed.
    this.pendingReview=undefined;this.mutationBusy=true;
    try{
      const r=this.expected(await this.request({case:'commitMetadata',value:{ownerSession,reviewId:pending.reviewId,reviewSha256:pending.sha}}),'mutationReceipt');
      return validateReceipt(r,pending.operationId,pending.sha);
    }catch(e){await this.dispose();throw new RpcProblem("Commit outcome unconfirmed. Reconnect and re-review operation "+pending.operationId);}
    finally{this.mutationBusy=false;}
  }
  async cancelReview(review:MutationReview):Promise<void>{
    const ownerSession=this.requireWriter(),pending=this.pendingReview;
    demand(pending&&pending.review===review&&!this.mutationBusy,'No matching review to cancel');
    this.pendingReview=undefined;this.mutationBusy=true;
    try{this.expected(await this.request({case:'cancelReview',value:{ownerSession,reviewId:pending.reviewId}}),'completed');}
    catch(e){await this.dispose();throw e;}finally{this.mutationBusy=false;}
  }
  async revokeWriter():Promise<void>{
    const ownerSession=this.requireWriter();demand(!this.mutationBusy,'Metadata operation in progress');
    this.pendingReview=undefined;this.pendingRecovery=undefined;this.recoveryInspection=undefined;this.writerSession=undefined;this.eventCursor=undefined;
    this.mutationBusy=true;
    try{
      this.expected(await this.request({case:'revokeWriter',value:{ownerSession}}),'completed');
      const c=await this.request({case:'capabilities',value:{}});
      demand(c.case==='capabilities'&&!c.value.mutation&&!c.value.committedEventPoll&&!c.value.ownerSession&&!c.value.metadataRecovery,'Writer revocation not verified');this.caps=c.value;
    }catch(e){await this.dispose();throw e;}finally{this.mutationBusy=false;}
  }
  /** Pull bounded committed receipts; reset means refetch the owner-visible tree, not replay a mutation. */
  async pollCommitted():Promise<CommittedEvents>{
    const ownerSession=this.requireWriter(),after=this.eventCursor;
    const page=this.expected(await this.request({case:'pollCommittedEvents',value:{ownerSession,after,limit:64}}),'committedEvents');
    try{
      demand(page.cursor&&opaque(page.cursor.epoch)&&page.events.length<=64,'Invalid committed event page');
      if(page.resetRequired){demand(page.events.length===0,'Reset response must be re-queried');}
      else{
        demand(after&&page.cursor.epoch===after.epoch&&page.cursor.sequence>=after.sequence,'Committed event cursor invalid');
        let previous=after.sequence;
        for(const event of page.events){demand(event.sequence===previous+1n&&event.receipt,'Committed event sequence gap');validateReceipt(event.receipt);previous=event.sequence;}
        demand(page.cursor.sequence===previous,'Committed event cursor does not match received events');
      }
      this.eventCursor={...page.cursor};return page;
    }catch(e){await this.dispose();throw e;}
  }
  private requireRecovery(){
    const owner=this.requireWriter();demand(this.canRecover,'This daemon does not advertise metadata recovery');return owner;
  }
  /** Explicit read-only inspection, scoped to one ledger operation. No replay. */
  async inspectRecovery(target:RecoveryTarget):Promise<RecoveryStatus>{
    const owner=this.requireRecovery(),inspect=recoveryRequest(target,owner);
    demand(!this.pendingReview&&!this.pendingRecovery&&!this.mutationBusy,'Resolve the current owner review first');
    this.recoveryInspection=undefined;
    this.mutationBusy=true;
    try{
      const status=validateRecoveryStatus(this.expected(await this.request({case:'inspectMetadataRecovery',value:inspect}),'recoveryStatus'),target);
      this.recoveryInspection={request:toBinary(InspectMetadataRecoverySchema,inspect),status,wire:toBinary(RecoveryStatusSchema,status)};
      return status;
    }catch(e){if(!(e instanceof RpcProblem&&e.code!==undefined))await this.dispose();throw e;}finally{this.mutationBusy=false;}
  }
  /** Review a freshly inspected native action only. A changed current head
   * requires a new inspection and owner decision, not an automatic retry. */
  async reviewRecovery(target:RecoveryTarget,status:RecoveryStatus):Promise<RecoveryReview>{
    const owner=this.requireRecovery(),inspect=recoveryRequest(target,owner),prior=this.recoveryInspection;
    demand(!this.pendingReview&&!this.pendingRecovery&&!this.mutationBusy&&prior&&prior.status===status&&exactBytes(prior.request,toBinary(InspectMetadataRecoverySchema,inspect))&&exactBytes(prior.wire,toBinary(RecoveryStatusSchema,status)),'Recovery state was not freshly inspected');
    demand(status.action!==RecoveryAction.NONE&&!status.requiresOriginalProposal,'No verified action available to review');
    this.recoveryInspection=undefined;this.mutationBusy=true;
    try{
      const review=this.expected(await this.request({case:'reviewMetadataRecovery',value:{inspect,expectedStateSha256:status.stateSha256}}),'recoveryReview');
      demand(review.status&&opaque(review.recoveryId),'Recovery review token missing');
      validateRecoveryStatus(review.status,target);
      demand(exactBytes(prior.wire,toBinary(RecoveryStatusSchema,review.status)),'Native recovery state changed; inspect again');
      this.pendingRecovery={review,wire:toBinary(RecoveryReviewSchema,review),recoveryId:review.recoveryId,stateSha256:status.stateSha256,operationId:status.operationId,reviewSha256:status.reviewSha256};
      return review;
    }catch(e){if(!(e instanceof RpcProblem&&e.code!==undefined))await this.dispose();throw e;}finally{this.mutationBusy=false;}
  }
  async cancelRecoveryReview(review:RecoveryReview):Promise<void>{
    const ownerSession=this.requireRecovery(),pending=this.pendingRecovery;
    demand(pending&&pending.review===review&&!this.mutationBusy,'No matching recovery review to cancel');
    this.pendingRecovery=undefined;this.mutationBusy=true;
    try{this.expected(await this.request({case:'cancelReview',value:{ownerSession,reviewId:pending.recoveryId}}),'completed');}
    catch(e){await this.dispose();throw e;}finally{this.mutationBusy=false;}
  }
  /** The only recovery mutation. Consume the owner-reviewed state token before
   * sending it; uncertain outcomes must be explicitly inspected again. */
  async commitRecovery(review:RecoveryReview):Promise<RecoveryOutcome>{
    const ownerSession=this.requireRecovery(),pending=this.pendingRecovery;
    demand(pending&&pending.review===review&&!this.mutationBusy&&exactBytes(pending.wire,toBinary(RecoveryReviewSchema,review)),'No matching recovery review to commit');
    this.pendingRecovery=undefined;this.mutationBusy=true;
    try{
      const outcome=this.expected(await this.request({case:'commitMetadataRecovery',value:{ownerSession,recoveryId:pending.recoveryId,stateSha256:pending.stateSha256}}),'recoveryOutcome');
      const target={operationId:pending.operationId,reviewSha256:pending.reviewSha256};
      demand(outcome.status,'Recovery outcome missing inspected state');validateRecoveryStatus(outcome.status,target);
      if(outcome.receipt)validateReceipt(outcome.receipt,pending.operationId,pending.reviewSha256);
      return outcome;
    }catch{await this.dispose();throw new RpcProblem('Recovery outcome unconfirmed. Reconnect and inspect operation '+pending.operationId);}
    finally{this.mutationBusy=false;}
  }
  private requireProgress(){
    demand(this.canReadProgress&&this.caps?.researchProgressSession,'Research progress read capability unavailable');
    return this.caps!;
  }
  /** Owner-selected project summary exact generation. No ambient project discovery. */
  async openResearchProgress(project:ResearchSummary):Promise<ResearchProgressHeader>{
    const caps=this.requireProgress();
    demand(canonicalUuid(project.id)&&project.generation>0n,'Choose a current research project');
    demand(this.progressViews.size+this.progressOpening<caps.researchProgressMaxViews,'Release another research progress view before opening');
    this.progressOpening++;
    try{
      const header=this.expected(await this.request({case:'openResearchProgress',value:{progressSession:caps.researchProgressSession,projectId:project.id,expectedProjectGeneration:project.generation}}),'researchProgressOpened');
      validateProgressHeader(header,project);
      const scope=fromBinary(ResearchProgressScopeSchema,toBinary(ResearchProgressScopeSchema,header.scope!));
      demand(!this.progressViews.has(scope.viewId),'Reused research progress view ID');
      this.progressViews.set(scope.viewId,{header,headerWire:toBinary(ResearchProgressHeaderSchema,header),scope,scopeWire:toBinary(ResearchProgressScopeSchema,scope),busy:false,issued:new Map(),attempts:new Map()});
      return header;
    }catch(e){if(!(e instanceof RpcProblem&&e.code!==undefined))await this.dispose();throw e;}
    finally{this.progressOpening--;}
  }
  /** Fetch one bounded row page with the exact held scope and a cursor issued
   * for this very selection. A stale head requires explicit Refresh/Open. */
  async readResearchProgress(header:ResearchProgressHeader,kind:ProgressSelectionInput,cursor?:ResearchProgressCursor):Promise<ResearchProgressPage>{
    const caps=this.requireProgress(),scope=header.scope,held=scope?this.progressViews.get(scope.viewId):undefined;
    demand(held&&held.header===header&&scope&&exactBytes(held.headerWire,toBinary(ResearchProgressHeaderSchema,header))&&exactBytes(held.scopeWire,toBinary(ResearchProgressScopeSchema,scope))&&!held.busy,'Research progress view is closed, changed or busy');
    const selection=create(ResearchProgressSelectionSchema,{kind});
    demand(['tasks','todos','attempts'].includes(selection.kind.case??''),'Choose a research projection');
    if(selection.kind.case==='todos'&&selection.kind.value.taskId!==undefined)demand(canonicalUuid(selection.kind.value.taskId),'Invalid selected task');
    if(selection.kind.case==='attempts')demand(canonicalUuid(selection.kind.value.taskId),'Invalid selected task');
    const key=Buffer.from(toBinary(ResearchProgressSelectionSchema,selection)).toString('hex');
    if(cursor){
      const prior=held.issued.get(key);
      demand(prior&&exactBytes(prior,toBinary(ResearchProgressCursorSchema,cursor)),'Cursor was not issued for this held view and selection');
    }
    held.issued.delete(key);held.busy=true;const limit=caps.researchProgressMaxPage;
    const offset=cursor?.nextOffset??0;
    try{
      const page=this.expected(await this.request({case:'readResearchProgressPage',value:{progressSession:caps.researchProgressSession,scope:held.scope,selection,cursor,limit}}),'researchProgressPage');
      validateProgressPage(page,held.header,held.scopeWire,selection,offset,limit);
      if(page.rows.case==='attempts'){
        for(const row of page.rows.value.rows){
          held.attempts.set(row.taskId+':'+row.attemptId,row.claimRevision);
          while(held.attempts.size>4096)held.attempts.delete(held.attempts.keys().next().value!);
        }
      }
      if(page.next){held.issued.set(key,toBinary(ResearchProgressCursorSchema,page.next));while(held.issued.size>128)held.issued.delete(held.issued.keys().next().value!);}
      return page;
    }catch(e){
      if(e instanceof RpcProblem&&e.code===-32031)throw new RpcProblem('Research progress changed or expired; refresh to open a new snapshot.',e.code);
      if(!(e instanceof RpcProblem&&e.code!==undefined))await this.dispose();throw e;
    }finally{held.busy=false;}
  }
  /** Actual scheduler journal metadata; not a model/Coordinator stream.
   * Caller advances the high-water mark only when nextAfterSequence is absent.
   * historyGap requires a new nonanimated baseline, never a replay.
   */
  async readResearchProgressEvents(header:ResearchProgressHeader,afterSequence:bigint,limit?:number,includeCoordinator=this.canReadCoordinatorEvents):Promise<ResearchProgressEventsPage>{
    const caps=this.requireProgress(),scope=header.scope,held=scope?this.progressViews.get(scope.viewId):undefined;
    demand(this.canReadProgressEvents&&held&&held.header===header&&scope&&!held.busy&&exactBytes(held.headerWire,toBinary(ResearchProgressHeaderSchema,header))&&exactBytes(held.scopeWire,toBinary(ResearchProgressScopeSchema,scope)),'Research progress event view unavailable, changed or busy');
    demand(!includeCoordinator||this.canReadCoordinatorEvents,'Coordinator event capability unavailable');
    const high=held.scope.scheduleRevision??0n,extent=limit??caps.researchProgressMaxPage;
    demand(typeof afterSequence==='bigint'&&afterSequence>=0n&&afterSequence<=high&&Number.isInteger(extent)&&extent>=1&&extent<=caps.researchProgressMaxPage,'Invalid research progress event watermark or limit');
    held.busy=true;
    try{
      const page=this.expected(await this.request({case:'readResearchProgressEvents',value:{progressSession:caps.researchProgressSession,scope:held.scope,afterSequence,limit:extent,includeCoordinatorEvents:includeCoordinator}}),'researchProgressEventsPage');
      validateProgressEventsPage(page,held.scopeWire,afterSequence,high,extent,includeCoordinator);
      return page;
    }catch(e){
      if(e instanceof RpcProblem&&e.code===-32031)throw new RpcProblem('Research progress changed or expired; refresh to open a new snapshot.',e.code);
      if(!(e instanceof RpcProblem&&e.code!==undefined))await this.dispose();throw e;
    }finally{held.busy=false;}
  }
  /** One bounded page from the same owner-reviewed journal, no actor
   * operations, arbitrary paths or provider runtime authority. */
  async readHandoffHistory(header:ResearchProgressHeader,participantId:string,afterSequence=0n,limit=32,eventId?:string):Promise<HandoffHistoryPage>{
    const caps=this.requireProgress(),scope=header.scope,held=scope?this.progressViews.get(scope.viewId):undefined;
    const id=(v:string)=>/^[a-f0-9]{8}-[a-f0-9]{4}-4[a-f0-9]{3}-[89ab][a-f0-9]{3}-[a-f0-9]{12}$/.test(v);
    demand(this.canReadHandoffHistory&&held&&held.header===header&&scope&&!held.busy&&exactBytes(held.headerWire,toBinary(ResearchProgressHeaderSchema,header))&&exactBytes(held.scopeWire,toBinary(ResearchProgressScopeSchema,scope)),'Handoff scope changed');
    const high=held.scope.scheduleRevision??0n;
    demand(id(participantId)&&typeof afterSequence==='bigint'&&afterSequence>=0n&&afterSequence<=high&&Number.isSafeInteger(limit)&&limit>=1&&limit<=32&&(!eventId||id(eventId)&&afterSequence===0n&&limit===1),'Invalid handoff cursor');
    const endpoint=(e:ResearchHandoffEndpoint)=>id(e.participantId)&&e.revision>0n&&(e.kind===ResearchHandoffEndpointKind.TASK?e.sessionEpoch===undefined&&(e.attemptId===undefined||id(e.attemptId)):e.kind===ResearchHandoffEndpointKind.COORDINATOR&&e.attemptId===undefined&&e.sessionEpoch!==undefined&&id(e.sessionEpoch));
    const safe=(v:string,max:number)=>!!v.trim()&&Array.from(v).length<=max&&!/[\u0000-\u001f\u007f-\u009f]/u.test(v);
    held.busy=true;
    try{
      const page=this.expected(await this.request({case:'readHandoffHistory',value:{progressSession:caps.researchProgressSession,scope:held.scope,participantId,afterSequence,limit,eventId}}),'handoffHistoryPage');
      demand(page.scope&&exactBytes(held.scopeWire,toBinary(ResearchProgressScopeSchema,page.scope))&&page.participantId===participantId&&page.rows.length<=limit&&(!eventId||page.rows.length===1)&&(!page.nextAfterSequence||page.rows.length===limit),'Handoff page scope changed');
      let previous=afterSequence;const seen=new Set<string>();
      for(const r of page.rows){
        const a=r.source,b=r.target,claimed=[ResearchHandoffState.API_CLAIMED,ResearchHandoffState.API_ADMITTED,ResearchHandoffState.API_UNCERTAIN].includes(r.state),admitted=r.state===ResearchHandoffState.API_ADMITTED;
        demand(a&&b&&endpoint(a)&&endpoint(b)&&a.participantId!==b.participantId&&id(r.eventId)&&!seen.has(r.eventId)&&(!eventId||r.eventId===eventId)&&r.sequence>previous&&r.revision>=r.sequence&&r.revision<=high&&r.projectGeneration>0n&&r.projectGeneration<=scope.projectGeneration&&(a.participantId===participantId?r.direction===ResearchHandoffDirection.OUTGOING:b.participantId===participantId&&r.direction===ResearchHandoffDirection.INCOMING)&&r.kind>=ResearchHandoffKind.EVIDENCE&&r.kind<=ResearchHandoffKind.PHASE_REPORT&&r.state>=ResearchHandoffState.QUEUED&&r.state<=ResearchHandoffState.API_UNCERTAIN&&safe(r.summary,128)&&r.createdMs>0n&&r.updatedMs>=r.createdMs&&r.attempts<=3&&r.referenceCount<=16&&r.artifactCount<=16&&r.todoCount<=32&&claimed===(r.receiveAttemptId!==undefined)&&claimed===(r.receiveSessionEpoch!==undefined)&&(r.receiveAttemptId===undefined||id(r.receiveAttemptId))&&(r.receiveSessionEpoch===undefined||id(r.receiveSessionEpoch))&&admitted===(r.admittedTurn!==undefined)&&(r.admittedTurn===undefined||r.admittedTurn>0n)&&!!eventId===!!r.detail,'Invalid actual handoff journal row');
        if(r.route)demand(validSignalRoute(r),'Invalid frozen signal route');
        if(r.ownerReplacement)projectOwnerReplacement(r);
        if(r.detail){const d=r.detail;demand(d.references.length===r.referenceCount&&d.artifacts.length===r.artifactCount&&d.remainingTodoIds.length===r.todoCount&&d.remainingTodoIds.every(id)&&d.references.every(v=>id(v.referenceId)&&id(v.unitId)&&v.referenceGeneration>0n&&v.unitRevision>0n&&v.status>=ResearchHandoffReferenceStatus.ATTACHED&&v.status<=ResearchHandoffReferenceStatus.DETACHED&&(v.doi===undefined||safe(v.doi,512))&&(v.locator.case===undefined||v.locator.case==='pdfPage'&&v.locator.value>0&&v.locator.value<=1000000||v.locator.case==='sectionTitle'&&safe(v.locator.value,128)))&&d.artifacts.every(v=>/^[0-9a-f]{64}$/.test(v.sha256)&&safe(v.relativePath,4096)&&!v.relativePath.includes('\\')&&!v.relativePath.includes(':')&&!v.relativePath.split('/').some(c=>!c||c==='.'||c==='..'))&&(r.kind===ResearchHandoffKind.VERIFICATION)===!!d.verification&&(!d.verification||d.verification.category>=ResearchHandoffVerificationCategory.LITERATURE_AUTHENTICITY&&d.verification.category<=ResearchHandoffVerificationCategory.CODE_REPRODUCTION&&d.verification.outcome>=ResearchHandoffVerificationOutcome.SUPPORTED&&d.verification.outcome<=ResearchHandoffVerificationOutcome.INCONCLUSIVE&&safe(d.verification.summary,128)&&d.verification.referenceIds.length<=16&&d.verification.artifactPaths.length<=16&&d.verification.referenceIds.every(id=>d.references.some(v=>v.referenceId===id))&&d.verification.artifactPaths.every(p=>d.artifacts.some(v=>v.relativePath===p))),'Invalid actual handoff detail');}
        previous=r.sequence;seen.add(r.eventId);
      }
      demand(page.nextAfterSequence===undefined||!eventId&&page.nextAfterSequence===previous,'Handoff cursor differs');return page;
    }catch(e){if(!(e instanceof RpcProblem&&e.code!==undefined))await this.dispose();throw e}finally{held.busy=false}
  }
  /** Project-wide route-only enqueue receipts from one held snapshot. No
   * per-participant scan and no payload or model authorization. */
  async readResearchEvidence(header:ResearchProgressHeader,selection:ResearchEvidenceSelection,offset=0){
    const caps=this.requireProgress(),scope=header.scope,held=scope?this.progressViews.get(scope.viewId):undefined;
    demand(this.canReadResearchEvidence&&held&&held.header===header&&scope&&!held.busy&&exactBytes(held.headerWire,toBinary(ResearchProgressHeaderSchema,header))&&exactBytes(held.scopeWire,toBinary(ResearchProgressScopeSchema,scope)),'Research evidence scope changed');
    demand([ResearchEvidenceSelection.REFERENCES,ResearchEvidenceSelection.CLAIMS].includes(selection)&&Number.isSafeInteger(offset)&&offset>=0&&offset<=0xffffffff,'Invalid evidence cursor');
    held.busy=true;
    try{
      const page=this.expected(await this.request({case:'readResearchEvidence',value:{progressSession:caps.researchProgressSession,scope:held.scope,selection,offset,limit:16}}),'researchEvidencePage');
      return projectEvidencePage(page,held.scope,selection,offset);
    }finally{held.busy=false}
  }
  async readBoardSignals(header:ResearchProgressHeader,afterSequence=0n,limit=32):Promise<BoardSignalsPage>{
    const caps=this.requireProgress(),scope=header.scope,held=scope?this.progressViews.get(scope.viewId):undefined;
    demand(this.canReadBoardSignals&&held&&held.header===header&&scope&&!held.busy&&exactBytes(held.headerWire,toBinary(ResearchProgressHeaderSchema,header))&&exactBytes(held.scopeWire,toBinary(ResearchProgressScopeSchema,scope)),'Board signal scope changed');
    const high=held.scope.scheduleRevision??0n;demand(afterSequence>=0n&&afterSequence<=high&&Number.isInteger(limit)&&limit>=1&&limit<=32,'Invalid board signal cursor');held.busy=true;
    try{
      const page=this.expected(await this.request({case:'readBoardSignals',value:{progressSession:caps.researchProgressSession,scope:held.scope,afterSequence,limit}}),'boardSignalsPage');
      demand(page.scope&&exactBytes(held.scopeWire,toBinary(ResearchProgressScopeSchema,page.scope))&&page.afterSequence===afterSequence&&page.highWaterSequence===high&&page.rows.length<=limit&&(page.nextAfterSequence===undefined||page.rows.length===limit),'Board signal page scope changed');
      let previous=afterSequence;const seen=new Set<string>();
      for(const r of page.rows){
        const a=r.source,b=r.target,claimed=[ResearchHandoffState.API_CLAIMED,ResearchHandoffState.API_ADMITTED,ResearchHandoffState.API_UNCERTAIN].includes(r.state),admitted=r.state===ResearchHandoffState.API_ADMITTED;
        demand(a&&b&&!r.ownerReplacement&&validSignalRoute(r)&&canonicalUuid(r.eventId)&&!seen.has(r.eventId)&&r.projectGeneration===scope.projectGeneration&&r.sequence>previous&&r.revision>=r.sequence&&r.revision<=high&&r.direction===ResearchHandoffDirection.OUTGOING&&!r.detail&&r.state>=ResearchHandoffState.QUEUED&&r.state<=ResearchHandoffState.API_UNCERTAIN&&r.summary.trim().length>0&&Array.from(r.summary).length<=128&&!/[\u0000-\u001f\u007f-\u009f]/u.test(r.summary)&&r.createdMs>0n&&r.updatedMs>=r.createdMs&&r.attempts<=3&&r.referenceCount<=16&&r.artifactCount<=16&&r.todoCount<=32&&claimed===(r.receiveAttemptId!==undefined)&&claimed===(r.receiveSessionEpoch!==undefined)&&(r.receiveAttemptId===undefined||canonicalUuid(r.receiveAttemptId))&&(r.receiveSessionEpoch===undefined||canonicalUuid(r.receiveSessionEpoch))&&admitted===(r.admittedTurn!==undefined)&&(r.admittedTurn===undefined||r.admittedTurn>0n),'Invalid board signal receipt');
        previous=r.sequence;seen.add(r.eventId);
      }
      demand(page.nextAfterSequence===undefined||page.nextAfterSequence===previous,'Board signal cursor differs');return page;
    }catch(e){if(!(e instanceof RpcProblem&&e.code!==undefined))await this.dispose();throw e}finally{held.busy=false}
  }
  /** Main progress from the same verified held view. recordedPhase is a
   * durable observation, never a claim that a process is running now. */
  async readCoordinatorProgress(header:ResearchProgressHeader,selection:CoordinatorPageKind,offset=0,limit?:number):Promise<CoordinatorProgressPage>{
    const caps=this.requireProgress(),scope=header.scope,held=scope?this.progressViews.get(scope.viewId):undefined;
    const extent=limit??caps.researchProgressMaxPage;
    demand(this.canReadCoordinatorProgress&&held&&held.header===header&&scope&&!held.busy&&exactBytes(held.headerWire,toBinary(ResearchProgressHeaderSchema,header))&&exactBytes(held.scopeWire,toBinary(ResearchProgressScopeSchema,scope)),'Coordinator progress view unavailable, changed or busy');
    demand([CoordinatorPageKind.CHECKLIST,CoordinatorPageKind.DELEGATIONS].includes(selection)&&Number.isInteger(offset)&&offset>=0&&offset<=4096&&Number.isInteger(extent)&&extent>=1&&extent<=caps.researchProgressMaxPage,'Invalid Coordinator progress selection');
    held.busy=true;
    try{
      const page=this.expected(await this.request({case:'readCoordinatorProgress',value:{progressSession:caps.researchProgressSession,scope:held.scope,selection,offset,limit:extent}}),'coordinatorProgressPage');
      const high=held.scope.scheduleRevision??0n,main=page.main,n=page.checklist.length+page.delegations.length,end=offset+n;
      const profile=(v:string)=>/^[a-zA-Z0-9_-]{1,64}$/.test(v);
      const role=(r:ResearchRoleReceipt|undefined,coordinator:boolean)=>!!r&&r.projectId===held.scope.projectId&&r.projectGeneration>0n&&r.projectGeneration<=held.scope.projectGeneration
        &&canonicalUuid(r.bindingId)&&r.bindingRevision>0n&&r.name.trim().length>0&&Array.from(r.name).length<=128
        &&(coordinator?r.role===ResearchRole.COORDINATOR:[ResearchRole.EXECUTOR,ResearchRole.VERIFIER,ResearchRole.REVIEWER,ResearchRole.WRITER,ResearchRole.RESEARCHER].includes(r.role));
      const bounded=(v:string,max:number)=>v.length>0&&v.trim()===v&&Array.from(v).length<=max&&!/[\u0000-\u001f\u007f-\u009f]/u.test(v);
      const text=(r:CoordinatorRecordedText|undefined,max:number,revision:bigint)=>r===undefined||bounded(r.value,max)&&r.sequence>0n&&r.sequence<=revision&&r.committedMs>0n
        &&profile(r.sourceProfileId)&&r.sourceProfileRevision>0n&&role(r.sourceRole,true)&&r.sourceRole?.projectGeneration===r.sourceProjectGeneration;
      demand(page.scope&&exactBytes(held.scopeWire,toBinary(ResearchProgressScopeSchema,page.scope))&&page.selection===selection&&page.offset===offset&&n<=extent
        &&offset<=page.total&&(offset<page.total||page.total===0)&&end<=page.total&&page.nextOffset===(end<page.total?end:undefined)&&(end>=page.total||n===extent)
        &&(selection===CoordinatorPageKind.CHECKLIST?page.delegations.length===0&&page.total<=256:page.checklist.length===0&&page.total<=4096),'Invalid Coordinator progress page');
      if(!main){demand(page.total===0&&n===0,'Absent Coordinator has rows');held.main=undefined;held.historyNext=undefined;return page;}
      demand(canonicalUuid(main.conversationId)&&main.revision>0n&&main.revision<=high&&main.updatedMs>0n&&profile(main.profileId)&&main.profileRevision>0n&&role(main.role,true)
        &&[CoordinatorRecordedPhase.RESERVED,CoordinatorRecordedPhase.ACTIVE,CoordinatorRecordedPhase.CLOSED,CoordinatorRecordedPhase.INTERRUPTED].includes(main.recordedPhase)
        &&text(main.title,16,main.revision)&&text(main.summary,128,main.revision)&&main.ownChecklistProgress&&main.ownChecklistProgress.done<=main.ownChecklistProgress.total&&main.ownChecklistProgress.total<=256,'Invalid recorded Coordinator main');
      const ids=new Set<string>();
      for(const i of page.checklist){
        demand(canonicalUuid(i.id)&&!ids.has(i.id)&&bounded(i.title,128)&&i.revision>0n&&i.revision<=main.revision&&i.createdMs>0n&&i.updatedMs>=i.createdMs
          &&[ResearchTodoStatus.PENDING,ResearchTodoStatus.RUNNING,ResearchTodoStatus.DONE,ResearchTodoStatus.INVALIDATED].includes(i.status),'Invalid Coordinator checklist item');
        ids.add(i.id);
      }
      let previous=0n;
      for(const d of page.delegations){
        demand(canonicalUuid(d.childTaskId)&&d.childTaskId!==main.conversationId&&!ids.has(d.childTaskId)&&d.sourceConversationId===main.conversationId
          &&d.sequence>previous&&d.sequence<=main.revision&&d.createdMs>0n&&role(d.sourceRole,true)&&role(d.targetRole,false)
          &&d.sourceRole?.projectGeneration===d.targetRole?.projectGeneration,'Invalid Coordinator delegation provenance');
        ids.add(d.childTaskId);previous=d.sequence;
      }
      if(held.main?.conversationId!==main.conversationId||held.main.revision!==main.revision){held.main={conversationId:main.conversationId,revision:main.revision};held.historyNext=undefined;}
      return page;
    }catch(e){
      if(e instanceof RpcProblem&&e.code===-32031)throw new RpcProblem('Research progress changed or expired; refresh to open a new snapshot.',e.code);
      if(!(e instanceof RpcProblem&&e.code!==undefined))await this.dispose();throw e;
    }finally{held.busy=false;}
  }
  async readCoordinatorHistory(header:ResearchProgressHeader,conversationId:string,mainRevision:bigint,cursor?:CoordinatorHistoryCursor,limit=8):Promise<CoordinatorHistoryPage>{
    const caps=this.requireProgress(),scope=header.scope,held=scope?this.progressViews.get(scope.viewId):undefined;
    demand(this.canReadCoordinatorHistory&&held&&held.header===header&&scope&&!held.busy&&held.main?.conversationId===conversationId&&held.main.revision===mainRevision&&exactBytes(held.headerWire,toBinary(ResearchProgressHeaderSchema,header))&&exactBytes(held.scopeWire,toBinary(ResearchProgressScopeSchema,scope)),'Coordinator archive scope was not issued');
    demand(Number.isInteger(limit)&&limit>=1&&limit<=8&&(!cursor||held.historyNext&&exactBytes(held.historyNext,toBinary(CoordinatorHistoryCursorSchema,cursor))),'Unissued Coordinator history cursor');
    held.busy=true;held.historyNext=undefined;
    try{
      const page=this.expected(await this.request({case:'readCoordinatorHistory',value:{progressSession:caps.researchProgressSession,scope:held.scope,conversationId,expectedMainRevision:mainRevision,cursor,limit}}),'coordinatorHistoryPage');
      demand(page.scope&&exactBytes(held.scopeWire,toBinary(ResearchProgressScopeSchema,page.scope))&&page.conversationId===conversationId&&page.mainRevision===mainRevision&&[ResearchArchiveAvailability.AVAILABLE,ResearchArchiveAvailability.MISSING,ResearchArchiveAvailability.UNAVAILABLE].includes(page.availability)&&page.totalTurns<=100000&&page.chunks.length<=limit,'Invalid Coordinator archive page');
      if(page.availability!==ResearchArchiveAvailability.AVAILABLE){demand(!cursor&&!page.totalTurns&&!page.chunks.length&&!page.next,'Invalid unavailable archive page');return page;}
      let expected={turnIndex:cursor?.turnIndex??0,origin:cursor?.origin??CoordinatorHistoryOrigin.HUMAN,byteOffset:cursor?.byteOffset??0};
      const same=(a:{turnIndex:number;origin:CoordinatorHistoryOrigin;byteOffset:number},b:{turnIndex:number;origin:CoordinatorHistoryOrigin;byteOffset:number})=>a.turnIndex===b.turnIndex&&a.origin===b.origin&&a.byteOffset===b.byteOffset;
      for(const c of page.chunks){
        const bytes=Buffer.byteLength(c.text,'utf8'),terminal=c.endedMs!==undefined,assistant=c.origin===CoordinatorHistoryOrigin.ASSISTANT;
        demand(same(expected,c)&&c.turnIndex<page.totalTurns&&canonicalUuid(c.sessionEpoch)&&c.turn>0n&&c.projectGeneration>0n&&c.projectGeneration<=held.scope.projectGeneration&&c.startedMs>0n&&(c.endedMs===undefined||c.endedMs>=c.startedMs)&&terminal===(c.outcome!==undefined)&&(!terminal||[ResearchTurnOutcome.COMPLETED,ResearchTurnOutcome.CANCELLED,ResearchTurnOutcome.FAILED,ResearchTurnOutcome.INTERRUPTED,ResearchTurnOutcome.CANCELLED_BEFORE_DISPATCH].includes(c.outcome!))&&(!assistant||terminal)&&(!c.sourceTruncated||assistant)&&(!c.telemetry||assistant&&c.byteOffset===0&&!!c.telemetry.statistics&&opaque(c.telemetry.receiptId))&&c.profileName.length>0&&Array.from(c.profileName).length<=128&&!/[\u0000-\u001f\u007f]/u.test(c.profileName)&&bytes<=8192&&!c.text.includes('\0')&&(bytes>0||c.messageComplete),'Invalid Coordinator archive chunk');
        expected=!c.messageComplete?{...expected,byteOffset:expected.byteOffset+bytes}:!assistant&&terminal?{...expected,origin:CoordinatorHistoryOrigin.ASSISTANT,byteOffset:0}:{turnIndex:expected.turnIndex+1,origin:CoordinatorHistoryOrigin.HUMAN,byteOffset:0};
      }
      demand(page.next?same(page.next,expected)&&expected.turnIndex<page.totalTurns&&page.chunks.length===limit:expected.turnIndex===page.totalTurns,'Invalid Coordinator archive continuation');
      if(page.next)held.historyNext=toBinary(CoordinatorHistoryCursorSchema,page.next);
      return page;
    }catch(e){if(e instanceof RpcProblem&&e.code===-32031)throw new RpcProblem('Research archive changed or expired; refresh to open a new snapshot.',e.code);if(!(e instanceof RpcProblem&&e.code!==undefined))await this.dispose();throw e;}finally{held.busy=false;}
  }
  /** HUMAN direction means the actual visible task instruction (it is not
   * evidence of direct owner authorship). Only canonical issued attempts. */
  async readTaskHistory(header:ResearchProgressHeader,taskId:string,attemptId:string,claimRevision:bigint,cursor?:CoordinatorHistoryCursor,limit=8):Promise<TaskHistoryPage>{
    const caps=this.requireProgress(),scope=header.scope,held=scope?this.progressViews.get(scope.viewId):undefined;
    demand(this.canReadTaskHistory&&held&&held.header===header&&scope&&!held.busy&&canonicalUuid(taskId)&&canonicalUuid(attemptId)&&held.attempts.get(taskId+':'+attemptId)===claimRevision&&exactBytes(held.headerWire,toBinary(ResearchProgressHeaderSchema,header))&&exactBytes(held.scopeWire,toBinary(ResearchProgressScopeSchema,scope)),'Task archive attempt was not issued');
    const prior=held.taskHistory;
    demand(Number.isInteger(limit)&&limit>=1&&limit<=8&&(!cursor||prior&&prior.taskId===taskId&&prior.attemptId===attemptId&&prior.claimRevision===claimRevision&&prior.next&&exactBytes(prior.next,toBinary(CoordinatorHistoryCursorSchema,cursor))),'Unissued task history cursor');
    held.busy=true;held.taskHistory={taskId,attemptId,claimRevision,epoch:cursor?prior?.epoch:undefined};
    try{
      const page=this.expected(await this.request({case:'readTaskHistory',value:{progressSession:caps.researchProgressSession,scope:held.scope,taskId,attemptId,expectedClaimRevision:claimRevision,cursor,limit}}),'taskHistoryPage');
      demand(page.scope&&exactBytes(held.scopeWire,toBinary(ResearchProgressScopeSchema,page.scope))&&page.taskId===taskId&&page.attemptId===attemptId&&page.claimRevision===claimRevision&&[ResearchArchiveAvailability.AVAILABLE,ResearchArchiveAvailability.MISSING,ResearchArchiveAvailability.UNAVAILABLE].includes(page.availability)&&page.totalTurns<=1024&&page.chunks.length<=limit,'Invalid task archive page');
      if(page.availability!==ResearchArchiveAvailability.AVAILABLE){demand(!cursor&&!page.totalTurns&&!page.chunks.length&&!page.next&&!page.sessionEpoch,'Invalid unavailable task history');return page;}
      demand(page.sessionEpoch&&canonicalUuid(page.sessionEpoch)&&page.totalTurns>0&&page.chunks.length>0&&(!cursor||prior?.epoch===page.sessionEpoch),'Invalid task archive epoch');
      let expected={turnIndex:cursor?.turnIndex??0,origin:cursor?.origin??CoordinatorHistoryOrigin.HUMAN,byteOffset:cursor?.byteOffset??0};
      const same=(a:{turnIndex:number;origin:CoordinatorHistoryOrigin;byteOffset:number},b:{turnIndex:number;origin:CoordinatorHistoryOrigin;byteOffset:number})=>a.turnIndex===b.turnIndex&&a.origin===b.origin&&a.byteOffset===b.byteOffset;
      for(const c of page.chunks){
        const bytes=Buffer.byteLength(c.text,'utf8'),assistant=c.origin===CoordinatorHistoryOrigin.ASSISTANT;
        demand(same(expected,c)&&c.turnIndex<page.totalTurns&&c.sessionEpoch===page.sessionEpoch&&c.turn>0n&&c.projectGeneration>0n&&c.projectGeneration<=held.scope.projectGeneration&&c.startedMs>0n&&c.endedMs!==undefined&&c.endedMs>=c.startedMs&&c.outcome!==undefined&&[ResearchTurnOutcome.COMPLETED,ResearchTurnOutcome.CANCELLED,ResearchTurnOutcome.FAILED,ResearchTurnOutcome.INTERRUPTED,ResearchTurnOutcome.CANCELLED_BEFORE_DISPATCH].includes(c.outcome)&&(!c.sourceTruncated||assistant)&&(!c.telemetry||assistant&&c.byteOffset===0&&!!c.telemetry.statistics&&opaque(c.telemetry.receiptId))&&(!assistant||c.byteOffset>0||!!c.telemetry)&&c.profileName.length>0&&Array.from(c.profileName).length<=128&&!/[\u0000-\u001f\u007f]/u.test(c.profileName)&&bytes<=8192&&!c.text.includes('\0')&&(bytes>0||c.messageComplete),'Invalid child archive chunk');
        expected=!c.messageComplete?{...expected,byteOffset:expected.byteOffset+bytes}:!assistant?{...expected,origin:CoordinatorHistoryOrigin.ASSISTANT,byteOffset:0}:{turnIndex:expected.turnIndex+1,origin:CoordinatorHistoryOrigin.HUMAN,byteOffset:0};
      }
      demand(page.next?same(page.next,expected)&&expected.turnIndex<page.totalTurns&&page.chunks.length===limit:expected.turnIndex===page.totalTurns,'Invalid child archive continuation');
      held.taskHistory.epoch=page.sessionEpoch;
      if(page.next)held.taskHistory.next=toBinary(CoordinatorHistoryCursorSchema,page.next);
      return page;
    }catch(e){if(e instanceof RpcProblem&&e.code===-32031)throw new RpcProblem('Research archive changed or expired; refresh to open a new snapshot.',e.code);if(!(e instanceof RpcProblem&&e.code!==undefined))await this.dispose();throw e;}finally{held.busy=false;}
  }
  async releaseResearchProgress(header:ResearchProgressHeader):Promise<void>{
    const caps=this.requireProgress(),scope=header.scope,held=scope?this.progressViews.get(scope.viewId):undefined;
    demand(held&&held.header===header&&!held.busy,'No exact held research progress view');
    this.progressViews.delete(held.scope.viewId);
    try{this.expected(await this.request({case:'releaseResearchProgress',value:{progressSession:caps.researchProgressSession,scope:held.scope}}),'completed');}
    catch(e){if(!(e instanceof RpcProblem&&e.code===-32031))throw e;}
  }
  private expected<C extends keyof ResponseValues>(r:Result,c:C): ResponseValues[C] {
    if (r.case !== c) {
      const e = new RpcProblem('Unexpected typed application response'); this.fail(e); throw e;
    }
    return r.value as ResponseValues[C];
  }
  private request(method:Method, signal?:AbortSignal): Promise<Result> {
    demand(this.caps && !this.closed && !signal?.aborted, 'Application RPC is closed or canceled');
    demand(this.queued < MAX_PENDING, 'Application RPC queue is full');
    ++this.queued;
    const result = this.queue.then(() => this.exchange(method,signal));
    this.queue = result.catch(() => undefined);
    return result.finally(() => --this.queued);
  }
  private async exchange(method:Method, signal?:AbortSignal): Promise<Result> {
    demand(!this.closed && !signal?.aborted && !this.current, 'Application RPC is closed, canceled or busy');
    const id = this.nextId++; demand(id <= MAX_ID,'Application request ID exhausted');
    const abort = () => this.fail(new RpcProblem('Application RPC canceled'));
    signal?.addEventListener('abort',abort,{once:true});
    try {
      const result = await new Promise<Result>((resolve,reject) => {
        const timer = setTimeout(() => this.fail(new RpcProblem('Application RPC deadline exceeded')),this.timeout);
        this.current = {id,resolve,reject,timer};
        this.reverseCount = 0;
        try { this.write({direction:{case:'applicationRequest',value:{requestId:id,method}}}); }
        catch { this.fail(new RpcProblem('Application RPC write failed')); }
        if (signal?.aborted) abort();
      });
      if (result.case === 'error') throw new RpcProblem('Application request rejected',result.value.code);
      return result;
    } finally { signal?.removeEventListener('abort',abort); }
  }
  private write(frame: MessageInitShape<typeof FrameSchema>) {
    demand(!this.closed && this.child.stdin.writable,'Application RPC write unavailable');
    this.child.stdin.write(encode(frame), error => { if (error) this.fail(new RpcProblem('Application RPC write failed')); });
  }
  private receive(frame:Frame) {
    demand(this.current && !this.closed,'Unexpected application RPC message');
    if (frame.direction.case === 'hostRequest') {
      const req = frame.direction.value;
      demand(++this.reverseCount <= 4,'Excess reverse Host requests');
      demand(req.requestId > this.lastHostId && req.requestId <= MAX_ID,'Invalid reverse Host RPC ID');
      this.lastHostId = req.requestId;
      let result: MessageInitShape<typeof HostResponseSchema>['result'];
      if (req.method.case === 'previewCapability') {
        let availability=PreviewAvailability.UNSUPPORTED;
        try { if (this.host.preview(req.method.value.kind) === PreviewAvailability.SUPPORTED) availability=PreviewAvailability.SUPPORTED; } catch {}
        result={case:'preview',value:{availability}};
      } else {
        result={case:'error',value:{code:-32601,message:'Host operation unsupported'}};
      }
      this.write({direction:{case:'hostResponse',value:{requestId:req.requestId,result}}});
      return;
    }
    demand(frame.direction.case === 'applicationResponse','Unsupported RPC direction');
    const reply=frame.direction.value;
    demand(reply.requestId===this.current.id && reply.result.case!==undefined,'Mismatched application response');
    const pending=this.current; this.current=undefined; clearTimeout(pending.timer); pending.resolve(reply.result);
  }
  private fail(error: Error) {
    if (this.current) {
      const p=this.current; this.current=undefined; clearTimeout(p.timer); p.reject(error);
    }
    void this.dispose();
  }
  dispose():Promise<void> {
    if (this.closing) return this.closing;
    this.closed = true;this.writerSession=undefined;this.pendingReview=undefined;this.pendingRecovery=undefined;this.recoveryInspection=undefined;this.eventCursor=undefined;this.progressViews.clear();
    if (this.current) {
      const p=this.current; this.current=undefined; clearTimeout(p.timer); p.reject(new RpcProblem('Application RPC disconnected'));
    }
    this.child.stdin.end();
    if (this.child.exitCode === null && this.child.signalCode === null) this.child.kill();
    const timer=setTimeout(()=>{if(this.child.exitCode===null&&this.child.signalCode===null)this.child.kill('SIGKILL');},1500);
    this.closing=this.exited.finally(()=>clearTimeout(timer));
    return this.closing;
  }
}
