import {ResearchEvidenceSelection,type ResearchEvidencePage,type LiteratureVerificationSummary,type ResearchProgressScope} from '../../../crates/litshop-rpc/proto/generated/ts/litshop/application/v1/application_pb';
import {decodeEvidencePage,validVerification,type VerificationSummary,type EvidencePage,type EvidenceQuery} from '../../../ui/webview/src/research-evidence-presentation';
const bibliographies=['','pending_record','claimed_unconfirmed','metadata_match','conflict','insufficient_evidence'] as const;
const originals=['','not_established','limited_html_integrity','integrity_conflict'] as const;
const associations=['','attached_exact','missing','detached','exact_unavailable'] as const;
const grades=['','supported','partial','contradicted','insufficient','unassessed'] as const;
const states=['','assessed','unassessed'] as const;
const availabilities=['','current_exact_manifest','historical_locator_metadata_only','unresolved'] as const;
const missing=['','source_unavailable','owner_cancelled','dispatch_uncertain','invalid_reply'] as const;
export function projectVerification(v:LiteratureVerificationSummary|undefined,revision:bigint,local:boolean):VerificationSummary|undefined{
 if(!v)return undefined;
 const result={unitRevision:v.unitRevision.toString(),bibliography:bibliographies[v.bibliography],original:originals[v.original],officialReceipts:v.officialReceipts,htmlOriginals:v.htmlOriginals,...(v.updatedMs!==undefined?{updatedMs:Number(v.updatedMs)}:{})};
 if(!validVerification(result,revision.toString(),local))throw Error('Invalid verification evidence');return result;
}
export function projectEvidencePage(page:ResearchEvidencePage,scope:ResearchProgressScope,selection:ResearchEvidenceSelection,offset:number):EvidencePage{
 if(!page.scope||page.scope.viewId!==scope.viewId||page.scope.projectId!==scope.projectId||page.scope.projectGeneration!==scope.projectGeneration||page.scope.scheduleRevision!==scope.scheduleRevision||page.scope.scheduleSha256!==scope.scheduleSha256||page.offset!==offset)throw Error('Research evidence scope changed');
 const query:EvidenceQuery={projectId:scope.projectId,generation:scope.projectGeneration.toString(),viewRevision:Number(scope.scheduleRevision??scope.projectGeneration),selection:selection===ResearchEvidenceSelection.REFERENCES?'references':'claims',offset};
 let rows:unknown[];
 if(selection===ResearchEvidenceSelection.REFERENCES&&page.rows.case==='references')rows=page.rows.value.rows.map(r=>({referenceId:r.referenceId,referenceGeneration:r.referenceGeneration.toString(),unitId:r.unitId,unitRevision:r.unitRevision.toString(),title:r.title,...(r.doi!==undefined?{doi:r.doi}:{}),association:associations[r.association],...(r.verification?{verification:projectVerification(r.verification,r.unitRevision,false)}:{}),claimCount:r.claimCount}));
 else if(selection===ResearchEvidenceSelection.CLAIMS&&page.rows.case==='claims')rows=page.rows.value.rows.map(r=>({sequence:r.sequence.toString(),revision:r.revision.toString(),projectGeneration:r.projectGeneration.toString(),referenceId:r.referenceId,unitId:r.unitId,unitRevision:r.unitRevision.toString(),...(r.sourceTitle!==undefined?{sourceTitle:r.sourceTitle}:{}),...(r.sourceDoi!==undefined?{sourceDoi:r.sourceDoi}:{}),
   locator:r.locator.case==='plaintext'?{kind:'plaintext',attachmentVersion:r.locator.value.attachmentVersion.toString(),offset:r.locator.value.offset.toString(),length:r.locator.value.length}:r.locator.case==='pdf'?{kind:'pdf',attachmentVersion:r.locator.value.attachmentVersion.toString(),page:r.locator.value.page}:undefined,
   sourceAvailability:availabilities[r.sourceAvailability],...(r.claimPreview!==undefined?{claimPreview:r.claimPreview}:{}),state:states[r.state],...(r.grade!==undefined?{grade:grades[r.grade]}:{}),...(r.reasonPreview!==undefined?{reasonPreview:r.reasonPreview}:{}),...(r.unavailable!==undefined?{unavailable:missing[r.unavailable]}:{}),...(r.observedTurn!==undefined?{observedTurn:r.observedTurn.toString()}:{}),
 }));
 else throw Error('Unexpected research evidence selection');
 const result=decodeEvidencePage({...query,rows,total:page.total,...(page.nextOffset!==undefined?{nextOffset:page.nextOffset}:{})},query);if(!result)throw Error('Invalid research evidence proof');return result;
}
