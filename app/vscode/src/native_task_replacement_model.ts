// Only an exact native owner-reviewed terminal task can be replaced. The
// review describes a durable archive/new Pending task/handoff, never launch.
import {create,toBinary} from '@bufbuild/protobuf';
import {createHash} from 'node:crypto';
import {validPermanentTaskTitle} from '../../../ui/webview/src/contracts';
import {NativeResearchTarget,ResearchTaskStatus,ResearchTodoStatus,ResearchRole,ResearchHandoffReferenceStatus,NativeTaskReplacementRequestSchema,ReviewNativeTaskReplacementSchema,ResearchHandoffReferenceSchema,ResearchHandoffArtifactSchema,type NativeTaskReplacementDraft,type NativeTaskReplacementRequest,type ReviewNativeTaskReplacement,type NativeTaskReplacementResult,type NativeReplacementTaskView,type ResearchRoleReceipt} from '../../../crates/litshop-rpc/proto/generated/ts/litshop/application/v1/application_pb';
export type ReplacementWitness={taskId:string;revision:bigint;attemptId:string;authoredTitle:string;permanentTitle?:string;status:ResearchTaskStatus;resultUsable:boolean;role:ResearchRoleReceipt;profileName:string;dependencies:string[];parentId?:string};
const uuid=(s:unknown):s is string=>typeof s==='string'&&s!=='00000000-0000-0000-0000-000000000000'&&/^[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}$/.test(s);
const v4=(s:unknown):s is string=>uuid(s)&&s[14]==='4'&&/[89ab]/.test(s[19]);
const positive=(n:unknown):n is bigint=>typeof n==='bigint'&&n>0n&&n<=18446744073709551615n;
const safe=(x:unknown,max:number,multi=false):x is string=>typeof x==='string'&&!!x.trim()&&Buffer.byteLength(x)<=max&&!/[\p{Cs}]/u.test(x)&&!(multi?/[\u0000-\u0008\u000b\u000c\u000e-\u001f\u007f-\u009f]/u:/\p{Cc}/u).test(x);
const plain=(x:unknown,max:number):x is string=>safe(x,max)&&x.trim()===x;
const digest=(v:unknown):v is string=>typeof v==='string'&&/^[0-9a-f]{64}$/.test(v);
const hash=(v:Uint8Array)=>createHash('sha256').update(v).digest('hex');
const exact=(a:Uint8Array,b:Uint8Array)=>Buffer.from(a).equals(Buffer.from(b));
const demand:(v:unknown)=>asserts v=v=>{if(!v)throw Error('Task replacement scope or receipt changed')};
export const replaceableStatus=(s:ResearchTaskStatus)=>[ResearchTaskStatus.SUCCEEDED,ResearchTaskStatus.FAILED,ResearchTaskStatus.CANCELLED,ResearchTaskStatus.INTERRUPTED].includes(s);
const anyTaskStatus=(s:ResearchTaskStatus)=>[ResearchTaskStatus.PENDING,ResearchTaskStatus.CLAIMED,ResearchTaskStatus.RUNNING,ResearchTaskStatus.SUCCEEDED,ResearchTaskStatus.FAILED,ResearchTaskStatus.CANCELLED,ResearchTaskStatus.INTERRUPTED,ResearchTaskStatus.INVALIDATED].includes(s);
const roleOk=(r:ResearchRoleReceipt|undefined)=>!!r&&uuid(r.projectId)&&positive(r.projectGeneration)&&uuid(r.bindingId)&&positive(r.bindingRevision)&&[ResearchRole.EXECUTOR,ResearchRole.VERIFIER,ResearchRole.REVIEWER,ResearchRole.WRITER,ResearchRole.RESEARCHER].includes(r.role)&&plain(r.name,128);
const sameRole=(a:ResearchRoleReceipt|undefined,b:ResearchRoleReceipt)=>!!a&&a.projectId===b.projectId&&a.projectGeneration===b.projectGeneration&&a.bindingId===b.bindingId&&a.bindingRevision===b.bindingRevision&&a.role===b.role&&a.name===b.name;
const relative=(s:unknown):s is string=>safe(s,4096)&&!/[\\:]/.test(s)&&s.split('/').every(x=>!!x&&x!=='.'&&x!=='..');
const distinct=(s:string[])=>new Set(s).size===s.length;
/** Preserve exact approved bytes but make direction-changing/invisible and
 * structural whitespace characters explicit in native consent. */
export function replacementApprovalVisible(value:string):string{
 const chars=Array.from(value);
 return chars.map((c,i)=>{
  if(c==='\\')return '\\\\';
  if(c===' '&&(i===0||i===chars.length-1)||c!==' '&&/\p{White_Space}/u.test(c)||/[\p{Cc}\u00ad\u034f\u061c\u180e\u200b-\u200f\u202a-\u202e\u2060-\u206f\ufeff\u{e0000}-\u{e007f}]/u.test(c))return '\\u{'+c.codePointAt(0)!.toString(16).toUpperCase().padStart(4,'0')+'}';
  return c;
 }).join('');
}
export function validReplacementDraft(d:NativeTaskReplacementDraft):boolean{
 return validPermanentTaskTitle(d.title)&&safe(d.prompt,16*1024,true)&&plain(d.reason,1024)&&plain(d.summary,512)&&Array.from(d.summary).length<=128&&d.references.length<=16&&d.artifacts.length<=16
 &&distinct(d.references.map(r=>r.referenceId))&&d.references.every(r=>uuid(r.referenceId)&&positive(r.referenceGeneration)&&uuid(r.unitId)&&positive(r.unitRevision)&&[ResearchHandoffReferenceStatus.ATTACHED,ResearchHandoffReferenceStatus.MISSING,ResearchHandoffReferenceStatus.DETACHED].includes(r.status)&&(r.doi===undefined||plain(r.doi,1024))&&(r.locator.case===undefined||r.locator.case==='pdfPage'&&Number.isSafeInteger(r.locator.value)&&r.locator.value>0||r.locator.case==='sectionTitle'&&plain(r.locator.value,512)))
 &&distinct(d.artifacts.map(a=>a.relativePath))&&d.artifacts.every(a=>relative(a.relativePath)&&digest(a.sha256));
}
export function validReplacementWitness(w:ReplacementWitness):boolean{
 return uuid(w.taskId)&&positive(w.revision)&&uuid(w.attemptId)&&safe(w.authoredTitle,512)&&(!Object.hasOwn(w,'permanentTitle')||w.permanentTitle===undefined||validPermanentTaskTitle(w.permanentTitle))&&replaceableStatus(w.status)&&typeof w.resultUsable==='boolean'&&roleOk(w.role)&&plain(w.profileName,256)&&w.dependencies.length<=64&&distinct(w.dependencies)&&w.dependencies.every(id=>uuid(id)&&id!==w.taskId)&&(w.parentId===undefined||uuid(w.parentId)&&w.parentId!==w.taskId);
}
const taskView=(v:NativeReplacementTaskView|undefined,head:bigint)=>!!v&&uuid(v.taskId)&&positive(v.revision)&&v.revision<=head&&safe(v.authoredTitle,512)&&(v.permanentTitle===undefined||validPermanentTaskTitle(v.permanentTitle))&&anyTaskStatus(v.status)&&typeof v.resultUsable==='boolean';
/** Validate the exact trusted-native selected row against the reviewed
 * preview before displaying any consent. No WebView-supplied scope/ID. */
export function validateReplacementReview(req:NativeTaskReplacementRequest,w:ReplacementWitness,r:ReviewNativeTaskReplacement){
 const s=req.scope,d=req.draft,p=r.preview;
 demand(s&&s.target===NativeResearchTarget.MANUAL&&uuid(s.ownerSession)&&uuid(s.projectId)&&positive(s.projectGeneration)&&s.taskId===w.taskId&&s.taskRevision===w.revision&&uuid(req.viewId)&&positive(req.expectedRevision)&&req.activeTurn===undefined&&(req.sessionEpoch===undefined||uuid(req.sessionEpoch))&&validReplacementWitness(w)&&w.role.projectId===s.projectId&&w.role.projectGeneration===s.projectGeneration&&d&&validReplacementDraft(d));
 demand(v4(r.reviewId)&&r.request&&exact(toBinary(NativeTaskReplacementRequestSchema,r.request),toBinary(NativeTaskReplacementRequestSchema,req))&&r.requestSha256===hash(toBinary(NativeTaskReplacementRequestSchema,req))&&r.reviewSha256===hash(toBinary(ReviewNativeTaskReplacementSchema,create(ReviewNativeTaskReplacementSchema,{...r,reviewSha256:''}))));
 demand(p&&p.projectId===s.projectId&&p.projectGeneration===s.projectGeneration&&positive(p.scheduleRevision)&&p.scheduleRevision>=w.revision&&p.graphRevision>=0n&&taskView(p.oldTask,p.scheduleRevision)&&p.oldTask!.taskId===w.taskId&&p.oldTask!.revision===w.revision&&p.oldTask!.authoredTitle===w.authoredTitle&&p.oldTask!.permanentTitle===w.permanentTitle&&p.oldTask!.status===w.status&&p.oldTask!.resultUsable===w.resultUsable&&p.oldAttemptId===w.attemptId&&v4(p.newTaskId)&&p.newTaskId!==w.taskId&&v4(p.handoffId)&&p.handoffId!==p.newTaskId&&p.handoffId!==w.taskId);
 demand(p.newTitle===d.title&&p.newPrompt===d.prompt&&p.reason===d.reason&&p.summary===d.summary&&sameRole(p.role,w.role)&&p.profileName===w.profileName);
 demand(p.dependencies.length===w.dependencies.length&&p.dependencies.every((x,i)=>taskView(x,p.scheduleRevision)&&x.taskId===w.dependencies[i])&&(!p.parent?w.parentId===undefined:taskView(p.parent,p.scheduleRevision)&&p.parent.taskId===w.parentId));
 demand(p.references.length===d.references.length&&p.references.every((x,i)=>exact(toBinary(ResearchHandoffReferenceSchema,x),toBinary(ResearchHandoffReferenceSchema,d.references[i])))&&p.artifacts.length===d.artifacts.length&&p.artifacts.every((x,i)=>exact(toBinary(ResearchHandoffArtifactSchema,x),toBinary(ResearchHandoffArtifactSchema,d.artifacts[i]))));
 demand(p.remainingTodos.length<=32&&distinct(p.remainingTodos.map(t=>t.todoId))&&p.remainingTodos.every(t=>uuid(t.todoId)&&positive(t.revision)&&t.revision<=p.scheduleRevision&&safe(t.title,512)&&[ResearchTodoStatus.PENDING,ResearchTodoStatus.RUNNING].includes(t.status)));
}
export function validateReplacementResult(review:ReviewNativeTaskReplacement,r:NativeTaskReplacementResult){
 const p=review.preview;demand(p?.oldTask&&r.applied&&r.reviewSha256===review.reviewSha256&&r.projectId===p.projectId&&r.projectGeneration===p.projectGeneration&&r.oldTaskId===p.oldTask.taskId&&r.oldRevision===p.oldTask.revision&&r.oldStatus===p.oldTask.status&&r.oldAttemptId===p.oldAttemptId&&r.newTaskId===p.newTaskId&&r.handoffId===p.handoffId&&r.sequence===p.scheduleRevision+1n&&r.newRevision===r.sequence&&positive(r.createdMs));
}
