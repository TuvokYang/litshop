//! Closed typed owner evidence projection. Never returns a transcript, raw
//! selected quotation, path, actor/profile identity or execution permission.
use crate::*;
use litshop_research::{research_evidence_view as e,literature_verification_view::OriginalDisplay,claim_assessment as c};
pub(crate) fn verification(v:e::VerificationSummary,unit_revision:u64)->LiteratureVerificationSummary{
    use e::BibliographicEvidenceState as B;use BibliographicEvidenceState as W;
    LiteratureVerificationSummary{unit_revision,bibliography:match v.bibliography{B::PendingRecord=>W::PendingRecord,B::ClaimedUnconfirmed=>W::ClaimedUnconfirmed,B::MetadataMatch=>W::MetadataMatch,B::Conflict=>W::Conflict,B::InsufficientEvidence=>W::InsufficientEvidence}as i32,
        original:match v.original{OriginalDisplay::NotEstablished=>OriginalEvidenceState::NotEstablished,OriginalDisplay::LimitedHtmlIntegrity=>OriginalEvidenceState::LimitedHtmlIntegrity,OriginalDisplay::IntegrityConflict=>OriginalEvidenceState::IntegrityConflict}as i32,
        official_receipts:v.official_receipts,html_originals:v.html_originals,updated_ms:v.updated_ms}
}
pub(crate) fn reference(v:e::ReferenceEvidenceRow)->ReferenceEvidenceRow{
    use e::AssociationEvidenceState as A;use ReferenceEvidenceAssociation as W;
    ReferenceEvidenceRow{reference_id:v.reference_id,reference_generation:v.reference_generation,unit_id:v.unit_id,unit_revision:v.unit_revision,title:v.title,doi:v.doi,
        association:match v.association{A::AttachedExact=>W::AttachedExact,A::Missing=>W::Missing,A::Detached=>W::Detached,A::ExactUnavailable=>W::ExactUnavailable}as i32,
        verification:v.verification.map(|s|verification(s,v.unit_revision)),claim_count:v.claim_count}
}
pub(crate) fn claim(v:e::ClaimEvidenceRow)->ClaimEvidenceRow{
    use c::ClaimEvidenceAvailability as A;use ClaimEvidenceAvailability as W;
    use c::ClaimGrade as G;use ClaimEvidenceGrade as WG;
    use c::ClaimUnavailable as U;use ClaimEvidenceUnavailable as WU;
    use claim_evidence_row::Locator;
    ClaimEvidenceRow{sequence:v.sequence,revision:v.revision,project_generation:v.project_generation,reference_id:v.reference_id,unit_id:v.unit_id,unit_revision:v.unit_revision,
        source_title:v.source_title,source_doi:v.source_doi,locator:Some(match v.locator{
            e::EvidenceLocator::Plaintext{attachment_version,offset,length}=>Locator::Plaintext(ClaimEvidencePlaintextLocator{attachment_version,offset,length}),
            e::EvidenceLocator::Pdf{attachment_version,page}=>Locator::Pdf(ClaimEvidencePdfLocator{attachment_version,page})}),
        source_availability:match v.source_availability{A::CurrentExactManifest=>W::CurrentExactManifest,A::HistoricalLocatorMetadataOnly=>W::HistoricalLocatorMetadataOnly,A::Unresolved=>W::Unresolved}as i32,
        claim_preview:v.claim_preview,state:if v.state==c::ClaimEffectiveStatus::Assessed{ClaimEvidenceState::Assessed}else{ClaimEvidenceState::Unassessed}as i32,
        grade:v.grade.map(|g|match g{G::Supported=>WG::Supported,G::Partial=>WG::Partial,G::Contradicted=>WG::Contradicted,G::Insufficient=>WG::Insufficient,G::Unassessed=>WG::Unassessed}as i32),
        reason_preview:v.reason_preview,unavailable:v.unavailable.map(|u|match u{U::SourceUnavailable=>WU::SourceUnavailable,U::OwnerCancelled=>WU::OwnerCancelled,U::DispatchUncertain=>WU::DispatchUncertain,U::InvalidReply=>WU::InvalidReply}as i32),observed_turn:v.observed_turn}
}
fn id(s:&str)->bool{uuid::Uuid::parse_str(s).is_ok_and(|u|!u.is_nil()&&u.to_string()==s)}
fn safe(s:&str,max:usize)->bool{s.chars().count()<=max&&!s.chars().any(char::is_control)&&litshop_plugins::execution_result_guard::ResultGuard::default().check_bytes(s.as_bytes()).is_ok()}
fn prose(v:&str,max:usize)->bool{safe(v,max)&&!e::contains_local_locator(v)}
fn doi(v:&str)->bool{v.len()<=512&&safe(v,512)&&litshop_core::identifier::normalize_doi(v).as_deref()==Some(v)}
pub(crate) fn valid_verification(v:&LiteratureVerificationSummary,revision:u64,local:bool)->bool{
    use BibliographicEvidenceState as B;use OriginalEvidenceState as O;
    v.unit_revision==revision&&revision>0&&B::try_from(v.bibliography).is_ok_and(|x|x!=B::Unspecified)&&O::try_from(v.original).is_ok_and(|x|x!=O::Unspecified)&&
    (!local||v.updated_ms.is_some())&&v.updated_ms.is_none_or(|v|v>0)&&v.official_receipts<=128&&v.html_originals<=128&&
    (v.bibliography!=B::MetadataMatch as i32||v.official_receipts>0)&&(v.original!=O::LimitedHtmlIntegrity as i32||v.html_originals>0)
}
pub(crate) fn valid_page(v:&ResearchEvidencePage,scope:&ResearchProgressScope,selection:ResearchEvidenceSelection,offset:u32,limit:u32)->bool{
    use research_evidence_page::Rows;
    if v.scope.as_ref()!=Some(scope)||v.offset!=offset||offset>v.total||!(1..=16).contains(&limit){return false}
    let count=match (selection,v.rows.as_ref()){
        (ResearchEvidenceSelection::References,Some(Rows::References(rows)))=>{
            let mut seen=std::collections::BTreeSet::new();
            if !rows.rows.iter().all(|r|id(&r.reference_id)&&seen.insert(&r.reference_id)&&id(&r.unit_id)&&r.reference_generation>0&&r.reference_generation<=scope.project_generation&&r.unit_revision>0&&prose(&r.title,256)&&r.doi.as_ref().is_none_or(|v|doi(v))&&ReferenceEvidenceAssociation::try_from(r.association).is_ok_and(|s|s!=ReferenceEvidenceAssociation::Unspecified)&&r.claim_count<=1024&&r.verification.as_ref().is_none_or(|v|r.association==ReferenceEvidenceAssociation::AttachedExact as i32&&valid_verification(v,r.unit_revision,false))){return false}
            rows.rows.len()
        }
        (ResearchEvidenceSelection::Claims,Some(Rows::Claims(rows)))=>{
            let mut prior=0;
            for r in &rows.rows{
                let assessed=r.state==ClaimEvidenceState::Assessed as i32;
                if r.sequence<=prior||r.revision<r.sequence||scope.schedule_revision.is_none_or(|h|r.revision>h)||r.project_generation==0||r.project_generation>scope.project_generation||
                    !id(&r.reference_id)||!id(&r.unit_id)||r.unit_revision==0||r.source_title.as_ref().is_some_and(|v|!prose(v,256))||r.source_doi.as_ref().is_some_and(|v|!doi(v))||
                    ClaimEvidenceAvailability::try_from(r.source_availability).is_err()||r.source_availability==0||r.claim_preview.as_ref().is_some_and(|v|!prose(v,128))||
                    (if assessed{!r.grade.is_some_and(|g|ClaimEvidenceGrade::try_from(g).is_ok_and(|s|s!=ClaimEvidenceGrade::Unspecified))||!r.observed_turn.is_some_and(|v|v>0)||r.unavailable.is_some()||r.reason_preview.as_ref().is_some_and(|v|!prose(v,128))}else{r.state!=ClaimEvidenceState::Unassessed as i32||r.grade.is_some()||r.observed_turn.is_some()||r.reason_preview.is_some()||r.unavailable.is_some_and(|v|ClaimEvidenceUnavailable::try_from(v).is_err()||v==0)})||
                    !match r.locator.as_ref(){Some(claim_evidence_row::Locator::Plaintext(p))=>p.attachment_version>0&&p.length>0&&p.length<=16384&&p.offset.checked_add(p.length.into()).is_some(),Some(claim_evidence_row::Locator::Pdf(p))=>p.attachment_version>0&&p.page>0,None=>false}
                {return false}
                prior=r.sequence;
            }
            rows.rows.len()
        }
        _=>return false,
    };
    let end=offset.saturating_add(count as u32);
    count<=limit as usize&&end<=v.total&&v.next_offset==(end<v.total).then_some(end)&&(end==v.total||count==limit as usize)
}
