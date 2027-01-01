// Extension-private held view and one-use reverse witness. A WebView click
// never carries a resident actor, attachment, credential or approval flag.
import {create,toBinary,type MessageInitShape} from '@bufbuild/protobuf';
import {createHash} from 'node:crypto';
import {NativeResidentControlRequestSchema,NativeResidentActorScopeSchema,NativeResidentTaskChoiceSchema,NativeResidentClaimSummarySchema,NativeResidentStopSchema,NativeResidentPhase as P,NativeResidentDoiProvider as D,NativeResidentClaimState as S,NativeResidentClaimGrade as G,type NativeResidentView,type NativeResidentActor,type NativeResidentActorScope,type NativeResidentTaskChoice,type NativeResidentReference,type NativeResidentLive,type NativeResearchScope,type NativeResidentClaimSummary,type NativeResidentControlRequest,type ReviewNativeResidentAction,type NativeResidentControlResult,type NativeResidentClaimSource} from '../../../crates/litshop-rpc/proto/generated/ts/litshop/application/v1/application_pb';
import {RpcProblem} from './rpc';
export type ResidentAction=NonNullable<MessageInitShape<typeof NativeResidentControlRequestSchema>['action']>;
const demand:(v:unknown)=>asserts v=v=>{if(!v)throw new RpcProblem('Native resident scope or receipt changed')};
const id=(v:unknown):v is string=>typeof v==='string'&&/^[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}$/.test(v)&&v!=='00000000-0000-0000-0000-000000000000';
const sha=(v:unknown):v is string=>typeof v==='string'&&/^[0-9a-f]{64}$/.test(v);
const positive=(v:bigint|undefined)=>v!==undefined&&v>0n;
const safe=(v:unknown,n:number):v is string=>typeof v==='string'&&!!v.trim()&&Buffer.byteLength(v)<=n&&!/[\u0000-\u0008\u000b\u000c\u000e-\u001f\u007f-\u009f\uD800-\uDFFF]/u.test(v);
const uniq=(v:readonly string[])=>new Set(v).size===v.length;
const hash=(v:string)=>createHash('sha256').update(v,'utf8').digest('hex');
const same=(a:Uint8Array,b:Uint8Array)=>Buffer.from(a).equals(Buffer.from(b));
const sameActor=(a:NativeResidentActor|undefined,b:NativeResidentActor|undefined)=>a===undefined?b===undefined:!!b&&a.projectId===b.projectId&&a.projectGeneration===b.projectGeneration&&a.taskId===b.taskId&&a.attemptId===b.attemptId&&a.sessionEpoch===b.sessionEpoch&&a.coordinatorEpoch===b.coordinatorEpoch;
const actor=(a:NativeResidentActor|undefined,s:NativeResearchScope,exact=true)=>!!a&&a.projectId===s.projectId&&positive(a.projectGeneration)&&(exact?a.projectGeneration===s.projectGeneration:a.projectGeneration<=s.projectGeneration)&&[a.taskId,a.attemptId,a.sessionEpoch,a.coordinatorEpoch].every(id);
const task=(t:NativeResidentTaskChoice)=>id(t.taskId)&&positive(t.taskRevision)&&safe(t.title,256)&&safe(t.profileName,256)&&(t.canLaunch||t.canRenew)&&(!t.reservationRebind||t.canRenew&&!t.canLaunch);
/** Separate the actor-only rebind gesture from ordinary scope renewal. The
 * wire reuses Renew, but its held task flag restricts the actual request. */
export function residentChoiceAllows(t:NativeResidentTaskChoice,operation:'launch'|'renew'|'rebind'){
 return operation==='rebind'?t.reservationRebind&&t.canRenew&&!t.canLaunch:!t.reservationRebind&&(operation==='launch'?t.canLaunch:t.canRenew);
}
export function residentReservationState(v:NativeResidentView):'ready'|'rebind'|'blocked'|undefined{
 if(!v.reservation)return undefined;
 if(v.schedulerAvailable&&v.coordinatorEpoch){
  if(v.taskChoices.some(t=>residentChoiceAllows(t,'rebind')))return 'rebind';
  if(v.taskChoices.some(t=>residentChoiceAllows(t,'launch')))return 'ready';
 }
 return 'blocked';
}
const ref=(r:NativeResidentReference,reviewed:boolean)=>id(r.referenceId)&&id(r.unitId)&&positive(r.unitRevision)&&safe(r.title,1024)&&(reviewed?sha(r.manifestSha256):r.manifestSha256===undefined);
const refs=(rows:NativeResidentReference[],reviewed:boolean)=>rows.length<=256&&uniq(rows.map(r=>r.referenceId))&&rows.every(r=>ref(r,reviewed));
const sameRef=(a:NativeResidentReference,b:NativeResidentReference,manifest=true)=>a.referenceId===b.referenceId&&a.unitId===b.unitId&&a.unitRevision===b.unitRevision&&a.title===b.title&&(!manifest||a.manifestSha256===b.manifestSha256);
export const RESIDENT_DOI_DISCLOSURE='Only the listed canonical DOI identifiers are disclosed to the selected registry; no file, title, author, project/task ID, API key or alternative provider is requested. The registry may record requests.';
/** Exact canonical bare DOI as normalized by the Rust identifier parser.
 * ASCII case folding only, dotted registrants permitted, no redirects/URL
 * normalization or whitespace accepted in a reverse source review. */
function canonicalDoi(v:unknown):v is string{
 if(!safe(v,384)||/[\p{White_Space}\p{Cc}]/u.test(v)||/[A-Z]/.test(v))return false;
 const match=/^10\.([0-9.]{4,32})\/(.+)$/u.exec(v);return !!match&&match[1].split('.').every(Boolean);
}
const provider=(p:number)=>p===D.CROSSREF||p===D.DATACITE;
const actorPhase=(p:P)=>[P.IDLE,P.NEEDS_SOURCE_REVIEW,P.WORKING].includes(p);
const stopPhase=(p:P)=>![P.STOPPED,P.STOPPING,P.STARTUP_FAILED].includes(p);
function live(l:NativeResidentLive,s:NativeResearchScope){return id(l.taskId)&&positive(l.taskRevision)&&safe(l.title,256)&&l.phase>=P.OPENING&&l.phase<=P.STARTUP_FAILED&&(l.attemptId===undefined||id(l.attemptId))&&(!l.actor||actor(l.actor,s)&&l.actor.taskId===l.taskId&&l.actor.attemptId===l.attemptId)&&refs(l.references,true)&&(l.associationRevision===undefined||sha(l.associationRevision))&&(l.doiProvider===D.UNSPECIFIED||provider(l.doiProvider))&&!(l.localOnly&&provider(l.doiProvider))&&(!actorPhase(l.phase)||!!l.actor&&sha(l.associationRevision))&&(![P.OPENING,P.STOPPED,P.STOPPING,P.STARTUP_FAILED].includes(l.phase)||!l.actor)}
function claim(c:NativeResidentClaimSummary,s:NativeResearchScope){return id(c.claimId)&&positive(c.createdSequence)&&c.updatedSequence>=c.createdSequence&&id(c.referenceId)&&sha(c.claimSha256)&&sha(c.quoteSha256)&&actor(c.approvalActor,s,false)&&c.state>=S.PENDING&&c.state<=S.UNASSESSED&&c.grade>=G.SUPPORTED&&c.grade<=G.UNASSESSED&&(c.state===S.ASSESSED||c.grade===G.UNASSESSED)}
export function validateResidentView(v:NativeResidentView,s:NativeResearchScope,after:bigint,limit:number,referenceOffset=0,referenceLimit=64){
 demand(id(v.viewId)&&(v.coordinatorEpoch===undefined||id(v.coordinatorEpoch))&&v.taskChoices.length<=64&&uniq(v.taskChoices.map(t=>t.taskId))&&v.taskChoices.every(task)&&(!v.taskChoices.length||v.coordinatorEpoch)&&refs(v.eligibleReferences,false)&&v.eligibleReferences.length<=referenceLimit&&v.eligibleReferenceTotal<=4096&&v.eligibleReferenceTotal>=referenceOffset+v.eligibleReferences.length&&(v.nextReferenceOffset===undefined?referenceOffset+v.eligibleReferences.length===v.eligibleReferenceTotal:v.nextReferenceOffset===referenceOffset+v.eligibleReferences.length&&v.eligibleReferences.length===referenceLimit&&v.nextReferenceOffset<v.eligibleReferenceTotal)&&(!v.live||live(v.live,s))&&(!v.live?.actor||v.live.actor.coordinatorEpoch===v.coordinatorEpoch)&&v.claims.length<=limit&&uniq(v.claims.map(c=>c.claimId)));
 const reservation=v.reservation;
 demand(reservation? id(reservation.taskId)&&positive(reservation.taskRevision)&&safe(reservation.title,256)&&!v.live&&v.taskChoices.length<=1&&(!v.taskChoices.length||v.schedulerAvailable)&&v.taskChoices.every(t=>t.taskId===reservation.taskId&&t.taskRevision===reservation.taskRevision&&t.title===reservation.title&&((residentChoiceAllows(t,'launch')&&!t.canRenew)||residentChoiceAllows(t,'rebind'))):!v.taskChoices.some(t=>t.reservationRebind));
 let prev=after;for(const c of v.claims){demand(claim(c,s)&&c.createdSequence>prev);if(c.state===S.RUNNING)demand(v.live?.actor&&sameActor(v.live.actor,c.approvalActor));prev=c.createdSequence}
 demand(v.nextClaimAfter===undefined||v.claims.length===limit&&v.claims.length>0&&v.nextClaimAfter===prev);return v;
}
export function residentActorScope(v:NativeResidentView):NativeResidentActorScope|undefined {
 const l=v.live;return v.schedulerAvailable&&l?.actor&&l.associationRevision&&actorPhase(l.phase)?create(NativeResidentActorScopeSchema,{actor:l.actor,associationRevision:l.associationRevision}):undefined;
}
const sameActorScope=(a:NativeResidentActorScope|undefined,b:NativeResidentActorScope|undefined)=>!!a&&!!b&&sameActor(a.actor,b.actor)&&a.associationRevision===b.associationRevision;
function sourceValid(a:NativeResidentClaimSource,quote:string){return id(a.unitId)&&positive(a.unitRevision)&&id(a.attachmentId)&&positive(a.attachmentVersion)&&sha(a.attachmentSha256)&&(a.locator.case==='plaintext'?a.locator.value.byteOffset>=0n&&a.locator.value.byteOffset+BigInt(a.locator.value.byteLength)<=18446744073709551615n&&a.locator.value.byteLength===Buffer.byteLength(quote)&&a.locator.value.byteLength>0&&a.locator.value.byteLength<=16384:a.locator.case==='pdfRegion'&&a.locator.value.page>0&&a.locator.value.rectPpm.length===4&&a.locator.value.rectPpm.every(n=>Number.isInteger(n)&&n>=0&&n<=1000000)&&a.locator.value.rectPpm[0]<a.locator.value.rectPpm[2]&&a.locator.value.rectPpm[1]<a.locator.value.rectPpm[3])}
export function residentRequest(v:NativeResidentView,action:ResidentAction,known:readonly NativeResidentReference[]=v.eligibleReferences):NativeResidentControlRequest{
 demand(v.schedulerAvailable&&v.scope&&action.case);const req=create(NativeResidentControlRequestSchema,{scope:v.scope,viewId:v.viewId,action}),a=req.action,l=v.live,witness=residentActorScope(v);
 if(a.case==='launch'||a.case==='renew'){
  const s=a.value.selection;demand(s&&v.coordinatorEpoch&&s.coordinatorEpoch===v.coordinatorEpoch&&s.referenceIds.length<=256&&uniq(s.referenceIds)&&s.referenceIds.every(id=>known.some(r=>r.referenceId===id)));
  const t=v.taskChoices.find(t=>t.taskId===s.taskId&&t.taskRevision===s.expectedTaskRevision);
  demand(t&&(a.case==='launch'?residentChoiceAllows(t,'launch'):a.value.reservationRebind?residentChoiceAllows(t,'rebind')&&v.reservation?.taskId===t.taskId&&v.reservation.taskRevision===t.taskRevision&&v.reservation.title===t.title&&s.referenceIds.length===0:residentChoiceAllows(t,'renew')));
 }else if(a.case==='doiSource')demand(sameActorScope(a.value.scope,witness)&&l?.phase===P.NEEDS_SOURCE_REVIEW&&!l.localOnly&&l.doiProvider===D.UNSPECIFIED&&provider(a.value.provider));
 else if(a.case==='localOnly')demand(sameActorScope(a.value,witness)&&l&&!l.localOnly&&l.doiProvider===D.UNSPECIFIED);
 else if(a.case==='queueClaim'){const x=a.value;demand(sameActorScope(x.scope,witness)&&safe(x.selectedQuote,16384)&&safe(x.claim,4096)&&x.source&&sourceValid(x.source,x.selectedQuote)&&l?.references.some(r=>r.referenceId===x.referenceId&&r.unitId===x.source!.unitId&&r.unitRevision===x.source!.unitRevision)&&(x.supersedes===undefined||id(x.supersedes)));}
 else if(a.case==='cancelClaim')demand(sameActorScope(a.value.scope,witness)&&v.claims.some(c=>c.claimId===a.value.claimId&&c.updatedSequence===a.value.expectedUpdatedSequence&&c.state===S.PENDING&&sameActor(c.approvalActor,witness?.actor)));
 else if(a.case==='stop')demand(l&&stopPhase(l.phase)&&id(l.attemptId)&&a.value.taskId===l.taskId&&a.value.expectedTaskRevision===l.taskRevision&&a.value.attemptId===l.attemptId&&sameActor(a.value.actor,l.actor));
 else demand(false);return req;
}
export function validateResidentReview(view:NativeResidentView,request:NativeResidentControlRequest,r:ReviewNativeResidentAction,known:readonly NativeResidentReference[]=view.eligibleReferences){
 demand(r.request&&same(toBinary(NativeResidentControlRequestSchema,request),toBinary(NativeResidentControlRequestSchema,r.request)));
 const a=request.action,p=r.preview;
 if(a.case==='launch'||a.case==='renew'){
  const s=a.value.selection!,t=view.taskChoices.find(t=>t.taskId===s.taskId);
  demand(p.case==='association'&&p.value.task&&t&&same(toBinary(NativeResidentTaskChoiceSchema,p.value.task),toBinary(NativeResidentTaskChoiceSchema,t))&&p.value.coordinatorEpoch===s.coordinatorEpoch&&p.value.reservationRebind===t.reservationRebind&&p.value.reservationRebind===(a.case==='renew'&&a.value.reservationRebind)&&(!t.reservationRebind||a.case==='renew'&&view.reservation?.taskId===t.taskId&&view.reservation.taskRevision===t.taskRevision&&view.reservation.title===t.title&&s.referenceIds.length===0&&p.value.references.length===0)&&sha(p.value.associationRevision)&&refs(p.value.references,true)&&p.value.references.length===s.referenceIds.length&&p.value.references.every(r=>s.referenceIds.includes(r.referenceId)&&known.some(x=>sameRef(x,r,false))));
  demand(a.case==='launch'?p.value.launch?.profileName===t.profileName&&positive(p.value.launch.profileRevision)&&(a.value.allowProfileAuth||!p.value.launch.persistentAuthHome&&!p.value.launch.environmentRefs.length)&&safe(p.value.reviewedPrompt,32*1024):!p.value.launch&&p.value.reviewedPrompt===undefined);
 }else if(a.case==='doiSource')demand(p.case==='doi'&&sameActorScope(a.value.scope,p.value.scope)&&a.value.provider===p.value.provider&&safe(p.value.routeSummary,32*1024)&&safe(p.value.disclosure,1024)&&p.value.disclosure===RESIDENT_DOI_DISCLOSURE&&p.value.canonicalDois.length<=256&&p.value.canonicalDois.every(canonicalDoi));
 else if(a.case==='localOnly')demand(p.case==='localOnly'&&sameActorScope(a.value,p.value));
 else if(a.case==='queueClaim')demand(p.case==='claim'&&sameActorScope(a.value.scope,p.value.scope)&&id(p.value.claimId)&&p.value.claimId!==a.value.supersedes&&p.value.claimSha256===hash(a.value.claim)&&p.value.quoteSha256===hash(a.value.selectedQuote)&&p.value.reference&&view.live?.references.some(x=>x.referenceId===a.value.referenceId&&sameRef(x,p.value.reference!)));
 else if(a.case==='cancelClaim'){const c=view.claims.find(c=>c.claimId===a.value.claimId);demand(c&&p.case==='cancelClaim'&&same(toBinary(NativeResidentClaimSummarySchema,c),toBinary(NativeResidentClaimSummarySchema,p.value)));}
 else if(a.case==='stop')demand(p.case==='stop'&&live(p.value,request.scope!)&&p.value.taskId===a.value.taskId&&p.value.taskRevision===a.value.expectedTaskRevision&&p.value.attemptId===a.value.attemptId&&sameActor(p.value.actor,a.value.actor)&&stopPhase(p.value.phase));
 else demand(false);
}
export function validateResidentOutcome(req:NativeResidentControlRequest,review:ReviewNativeResidentAction,result:NativeResidentControlResult){
 const a=req.action,o=result.outcome,p=review.preview;
 if(a.case==='launch')demand(o.case==='launched'&&o.value.taskId===a.value.selection?.taskId&&id(o.value.attemptId));
 else if(a.case==='renew')demand(o.case==='renewed'&&o.value.taskId===a.value.selection?.taskId&&o.value.taskRevision>a.value.selection.expectedTaskRevision);
 else if(a.case==='doiSource')demand(o.case==='doiAttached'&&o.value.provider===a.value.provider&&sameActorScope(o.value.scope,a.value.scope));
 else if(a.case==='localOnly')demand(o.case==='localOnly'&&sameActorScope(o.value,a.value));
 else if(a.case==='queueClaim')demand(o.case==='claimQueued'&&p.case==='claim'&&o.value.claimId===p.value.claimId&&o.value.claimSha256===p.value.claimSha256&&o.value.quoteSha256===p.value.quoteSha256);
 else if(a.case==='cancelClaim')demand(o.case==='claimCancelled'&&p.case==='cancelClaim'&&o.value.claimId===p.value.claimId&&o.value.claimSha256===p.value.claimSha256&&o.value.quoteSha256===p.value.quoteSha256);
 else if(a.case==='stop')demand(o.case==='stopAccepted'&&same(toBinary(NativeResidentStopSchema,o.value),toBinary(NativeResidentStopSchema,a.value)));
 else demand(false);
}
