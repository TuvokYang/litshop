//! Native owner resident verification wire and review fence. This lane never
//! owns a second StudyStore or accepts source evidence supplied by a model.
use crate::*;
use litshop_plugins::execution_result_guard::ResultGuard;
use prost::Message;
use sha2::{Digest,Sha256};
use std::collections::BTreeSet;
use uuid::Uuid;
use native_resident_control_request::Action;
use native_resident_control_result::Outcome;
use review_native_resident_action::Preview;

type Wire<T>=Result<T,RpcError>;
fn unavailable()->RpcError{RpcError::new(-32164,"Native resident verification unavailable")}
fn stale()->RpcError{RpcError::new(-32165,"Resident view, actor or reference scope changed; reload")}
fn denied()->RpcError{RpcError::new(-32166,"Exact native resident review denied or unavailable")}
fn uncertain()->RpcError{RpcError::new(-32167,"Resident operation outcome cannot be verified; inspect current state, do not replay")}
fn invalid()->RpcError{RpcError::new(-32602,"Invalid native resident verification request")}
fn oversized()->RpcError{RpcError::new(-32004,"Native resident review exceeds frame budget")}
fn id()->String{Uuid::new_v4().to_string()}
fn uuid(s:&str)->bool{Uuid::parse_str(s).is_ok_and(|v|!v.is_nil()&&v.to_string()==s)}
fn sha(s:&str)->bool{s.len()==64&&s.bytes().all(|b|b.is_ascii_digit()||(b'a'..=b'f').contains(&b))}
fn bytes_digest(s:&str)->String{format!("{:x}",Sha256::digest(s.as_bytes()))}
fn digest(m:&impl Message)->String{format!("{:x}",Sha256::digest(m.encode_to_vec()))}
fn review_digest(m:&ReviewNativeResidentAction)->String{let mut v=m.clone();v.review_sha256.clear();digest(&v)}
fn text(s:&str,max:usize,guard:&ResultGuard)->bool{!s.trim().is_empty()&&s.len()<=max&&!s.chars().any(|c|c.is_control()&&!matches!(c,'\r'|'\n'|'\t'))&&guard.check_bytes(s.as_bytes()).is_ok()}
fn scope_main(s:&NativeResearchScope)->bool{uuid(&s.owner_session)&&uuid(&s.project_id)&&s.project_generation>0&&s.target==NativeResearchTarget::Main as i32&&s.task_id.is_none()&&s.task_revision.is_none()}
fn actor(a:&NativeResidentActor)->bool{a.project_generation>0&&[&a.project_id,&a.task_id,&a.attempt_id,&a.session_epoch,&a.coordinator_epoch].into_iter().all(|s|uuid(s))}
fn current_actor(a:&NativeResidentActor,s:&NativeResearchScope)->bool{actor(a)&&a.project_id==s.project_id&&a.project_generation==s.project_generation}
fn actor_scope(a:&NativeResidentActorScope,s:&NativeResearchScope)->bool{sha(&a.association_revision)&&a.actor.as_ref().is_some_and(|a|current_actor(a,s))}
fn provider(p:i32)->bool{matches!(NativeResidentDoiProvider::try_from(p),Ok(NativeResidentDoiProvider::Crossref|NativeResidentDoiProvider::Datacite))}
fn selection(s:&NativeResidentSelection)->bool{uuid(&s.task_id)&&s.expected_task_revision>0&&uuid(&s.coordinator_epoch)&&s.reference_ids.len()<=256&&s.reference_ids.iter().all(|r|uuid(r))&&s.reference_ids.iter().collect::<BTreeSet<_>>().len()==s.reference_ids.len()}
fn task(t:&NativeResidentTaskChoice,guard:&ResultGuard)->bool{uuid(&t.task_id)&&t.task_revision>0&&text(&t.title,256,guard)&&text(&t.profile_name,256,guard)&&(t.can_launch||t.can_renew)&&(!t.reservation_rebind||t.can_renew&&!t.can_launch)}
fn reference(r:&NativeResidentReference,reviewed:bool,guard:&ResultGuard)->bool{uuid(&r.reference_id)&&uuid(&r.unit_id)&&r.unit_revision>0&&r.manifest_sha256.as_ref().is_some_and(|d|sha(d))==reviewed&&r.manifest_sha256.is_some()==reviewed&&text(&r.title,1024,guard)}
fn refs(rows:&[NativeResidentReference],reviewed:bool,guard:&ResultGuard)->bool{rows.len()<=256&&rows.iter().all(|r|reference(r,reviewed,guard))&&rows.iter().map(|r|&r.reference_id).collect::<BTreeSet<_>>().len()==rows.len()}
fn source(s:&NativeResidentClaimSource)->bool{
    use native_resident_claim_source::Locator;
    uuid(&s.unit_id)&&s.unit_revision>0&&uuid(&s.attachment_id)&&s.attachment_version>0&&sha(&s.attachment_sha256)&&match s.locator.as_ref(){
        Some(Locator::Plaintext(p))=>(1..=16384).contains(&p.byte_length)&&p.byte_offset.checked_add(u64::from(p.byte_length)).is_some(),
        Some(Locator::PdfRegion(p))=>p.page>0&&p.rect_ppm.len()==4&&p.rect_ppm.iter().all(|c|*c<=1_000_000)&&p.rect_ppm[0]<p.rect_ppm[2]&&p.rect_ppm[1]<p.rect_ppm[3],_=>false
    }
}
fn stop(s:&NativeResidentStop,scope:&NativeResearchScope)->bool{uuid(&s.task_id)&&s.expected_task_revision>0&&s.attempt_id.as_ref().is_some_and(|v|uuid(v))&&s.actor.as_ref().is_none_or(|a|current_actor(a,scope)&&a.task_id==s.task_id&&Some(&a.attempt_id)==s.attempt_id.as_ref())}
fn valid_action(req:&NativeResidentControlRequest,guard:&ResultGuard)->bool{
    let Some(s)=req.scope.as_ref().filter(|s|scope_main(s))else{return false};
    uuid(&req.view_id)&&match req.action.as_ref(){
        Some(Action::Launch(v))=>v.selection.as_ref().is_some_and(selection),
        Some(Action::Renew(v))=>v.selection.as_ref().is_some_and(|s|selection(s)&&(!v.reservation_rebind||s.reference_ids.is_empty())),
        Some(Action::DoiSource(v))=>provider(v.provider)&&v.scope.as_ref().is_some_and(|a|actor_scope(a,s)),
        Some(Action::LocalOnly(v))=>actor_scope(v,s),
        Some(Action::QueueClaim(v))=>v.scope.as_ref().is_some_and(|a|actor_scope(a,s))&&uuid(&v.reference_id)&&v.source.as_ref().is_some_and(|s|source(s)&&match s.locator.as_ref(){Some(native_resident_claim_source::Locator::Plaintext(p))=>p.byte_length as usize==v.selected_quote.len(),_=>true})&&text(&v.selected_quote,16384,guard)&&text(&v.claim,4096,guard)&&v.supersedes.as_ref().is_none_or(|id|uuid(id)),
        Some(Action::CancelClaim(v))=>v.scope.as_ref().is_some_and(|a|actor_scope(a,s))&&uuid(&v.claim_id)&&v.expected_updated_sequence>0,
        Some(Action::Stop(v))=>stop(v,s),None=>false
    }
}
fn live(v:&NativeResidentLive,s:&NativeResearchScope,guard:&ResultGuard)->bool{
    use NativeResidentPhase as P;
    let Some(p)=P::try_from(v.phase).ok().filter(|p|*p!=P::Unspecified)else{return false};
    uuid(&v.task_id)&&v.task_revision>0&&text(&v.title,256,guard)&&v.attempt_id.as_ref().is_none_or(|id|uuid(id))&&v.actor.as_ref().is_none_or(|a|current_actor(a,s)&&a.task_id==v.task_id&&Some(&a.attempt_id)==v.attempt_id.as_ref())&&refs(&v.references,true,guard)&&v.association_revision.as_ref().is_none_or(|d|sha(d))
        &&(v.doi_provider==NativeResidentDoiProvider::Unspecified as i32||provider(v.doi_provider))&&!(v.local_only&&provider(v.doi_provider))
        &&(!matches!(p,P::Idle|P::NeedsSourceReview|P::Working)||v.actor.is_some()&&v.association_revision.is_some())
        &&(!matches!(p,P::Opening|P::Stopped|P::Stopping|P::StartupFailed)||v.actor.is_none())
}
fn claim(c:&NativeResidentClaimSummary,s:&NativeResearchScope)->bool{
    let state=NativeResidentClaimState::try_from(c.state);
    let grade=NativeResidentClaimGrade::try_from(c.grade);
    uuid(&c.claim_id)&&c.created_sequence>0&&c.updated_sequence>=c.created_sequence&&uuid(&c.reference_id)&&sha(&c.claim_sha256)&&sha(&c.quote_sha256)
        &&c.approval_actor.as_ref().is_some_and(|a|actor(a)&&a.project_id==s.project_id&&a.project_generation<=s.project_generation)
        &&state.is_ok_and(|st|st!=NativeResidentClaimState::Unspecified)&&grade.is_ok_and(|g|g!=NativeResidentClaimGrade::Unspecified)
        &&(c.state==NativeResidentClaimState::Assessed as i32||c.grade==NativeResidentClaimGrade::Unassessed as i32)
}
fn reservation_view(v:&NativeResidentView,guard:&ResultGuard)->bool{
    let Some(r)=v.reservation.as_ref()else{return !v.task_choices.iter().any(|t|t.reservation_rebind)};
    uuid(&r.task_id)&&r.task_revision>0&&text(&r.title,256,guard)&&v.live.is_none()&&v.task_choices.len()<=1&&
        v.task_choices.iter().all(|t|t.task_id==r.task_id&&t.task_revision==r.task_revision&&t.title==r.title)
}
fn reference_limit(req:&NativeResidentViewRequest)->usize{if req.reference_limit==0{64}else{req.reference_limit as usize}}
pub(crate) fn valid_view(req:&NativeResidentViewRequest,v:&NativeResidentView)->bool{
    let guard=ResultGuard::default();let Some(s)=req.scope.as_ref().filter(|s|scope_main(s))else{return false};
    let limit=reference_limit(req);let Some(remaining)=v.eligible_reference_total.checked_sub(req.reference_offset)else{return false};let count=(remaining as usize).min(limit);let end=req.reference_offset+count as u32;
    req.claim_limit<=32&&limit<=256&&v.eligible_reference_total<=4096&&v.eligible_references.len()==count&&v.next_reference_offset==(end<v.eligible_reference_total).then_some(end)&&v.scope==req.scope&&uuid(&v.view_id)&&v.coordinator_epoch.as_ref().is_none_or(|id|uuid(id))&&v.task_choices.len()<=64&&v.task_choices.iter().all(|t|task(t,&guard))&&v.task_choices.iter().map(|t|&t.task_id).collect::<BTreeSet<_>>().len()==v.task_choices.len()&&
        reservation_view(v,&guard)&&(v.task_choices.is_empty()||v.coordinator_epoch.is_some())&&refs(&v.eligible_references,false,&guard)&&v.live.as_ref().is_none_or(|l|live(l,s,&guard))&&v.live.as_ref().and_then(|l|l.actor.as_ref()).is_none_or(|a|v.coordinator_epoch.as_ref()==Some(&a.coordinator_epoch))&&v.claims.len()<=req.claim_limit as usize&&v.claims.iter().all(|c|claim(c,s)&&c.created_sequence>req.claim_after_sequence)&&v.claims.windows(2).all(|r|r[0].created_sequence<r[1].created_sequence)
        &&v.next_claim_after.is_none_or(|n|v.claims.len()==req.claim_limit as usize&&v.claims.last().is_some_and(|r|r.created_sequence==n))
}
fn same_refs(a:&[NativeResidentReference],b:&[String])->bool{a.len()==b.len()&&a.iter().map(|r|&r.reference_id).collect::<BTreeSet<_>>()==b.iter().collect::<BTreeSet<_>>()}
fn association(r:&NativeResidentAssociationReview,s:&NativeResidentSelection,is_launch:bool,guard:&ResultGuard)->bool{
    r.task.as_ref().is_some_and(|t|task(t,guard)&&t.task_id==s.task_id&&t.task_revision==s.expected_task_revision&&t.reservation_rebind==r.reservation_rebind&&(if is_launch{t.can_launch&&!t.reservation_rebind}else{t.can_renew}))&&
        (!r.reservation_rebind||!is_launch&&s.reference_ids.is_empty()&&r.references.is_empty())&&sha(&r.association_revision)&&refs(&r.references,true,guard)&&same_refs(&r.references,&s.reference_ids)&&r.coordinator_epoch==s.coordinator_epoch&&
        if is_launch{r.launch.as_ref().is_some_and(|l|crate::native_research_owner::valid_launch(l,guard)&&r.task.as_ref().is_some_and(|t|l.profile_name==t.profile_name))&&r.reviewed_prompt.as_ref().is_some_and(|p|text(p,32*1024,guard))}
        else{r.launch.is_none()&&r.reviewed_prompt.is_none()}
}
const DOI_DISCLOSURE:&str="Only the listed canonical DOI identifiers are disclosed to the selected registry; no file, title, author, project/task ID, API key or alternative provider is requested. The registry may record requests.";
fn valid_doi(d:&NativeResidentDoiReview,r:&NativeResidentDoiSource,guard:&ResultGuard)->bool{
    d.scope==r.scope&&d.provider==r.provider&&text(&d.route_summary,32*1024,guard)&&d.disclosure==DOI_DISCLOSURE&&text(&d.disclosure,1024,guard)&&d.canonical_dois.len()<=256&&d.canonical_dois.iter().all(|s|s.len()<=384&&litshop_core::identifier::normalize_doi(s).as_deref()==Some(s.as_str())&&guard.check_bytes(s.as_bytes()).is_ok())
}
fn valid_claim_review(c:&NativeResidentClaimReview,r:&NativeResidentQueueClaim,guard:&ResultGuard)->bool{
    c.scope==r.scope&&uuid(&c.claim_id)&&r.supersedes.as_ref()!=Some(&c.claim_id)&&c.claim_sha256==bytes_digest(&r.claim)&&c.quote_sha256==bytes_digest(&r.selected_quote)&&c.reference.as_ref().is_some_and(|v|reference(v,true,guard)&&v.reference_id==r.reference_id&&r.source.as_ref().is_some_and(|s|s.unit_id==v.unit_id&&s.unit_revision==v.unit_revision))
}
fn cancel_matches(c:&NativeResidentClaimSummary,r:&NativeResidentCancelClaim,s:&NativeResearchScope)->bool{
    claim(c,s)&&c.state==NativeResidentClaimState::Pending as i32&&c.claim_id==r.claim_id&&c.updated_sequence==r.expected_updated_sequence&&c.approval_actor.as_ref()==r.scope.as_ref().and_then(|a|a.actor.as_ref())
}
fn stop_matches(v:&NativeResidentLive,r:&NativeResidentStop,s:&NativeResearchScope,guard:&ResultGuard)->bool{
    live(v,s,guard)&&v.task_id==r.task_id&&v.task_revision==r.expected_task_revision&&v.attempt_id==r.attempt_id&&v.actor==r.actor&&!matches!(NativeResidentPhase::try_from(v.phase),Ok(NativeResidentPhase::Stopped|NativeResidentPhase::Stopping|NativeResidentPhase::StartupFailed))
}
pub(crate) fn valid_review(req:&NativeResidentControlRequest,v:&ReviewNativeResidentAction)->bool{valid_review_with_guard(req,v,&ResultGuard::default())}
fn valid_review_with_guard(req:&NativeResidentControlRequest,v:&ReviewNativeResidentAction,guard:&ResultGuard)->bool{
    if !valid_action(req,guard)||!uuid(&v.review_id)||v.request.as_ref()!=Some(req)||v.request_sha256!=digest(req)||v.review_sha256!=review_digest(v){return false}
    let s=req.scope.as_ref().unwrap();
    match (req.action.as_ref(),v.preview.as_ref()){
        (Some(Action::Launch(a)),Some(Preview::Association(r)))=>a.selection.as_ref().is_some_and(|s|association(r,s,true,guard))&&r.launch.as_ref().is_some_and(|l|a.allow_profile_auth||l.environment_refs.is_empty()&&!l.persistent_auth_home),
        (Some(Action::Renew(a)),Some(Preview::Association(r)))=>a.reservation_rebind==r.reservation_rebind&&a.selection.as_ref().is_some_and(|s|association(r,s,false,guard)),
        (Some(Action::DoiSource(a)),Some(Preview::Doi(r)))=>valid_doi(r,a,guard),
        (Some(Action::LocalOnly(a)),Some(Preview::LocalOnly(r)))=>a==r,
        (Some(Action::QueueClaim(a)),Some(Preview::Claim(r)))=>valid_claim_review(r,a,guard),
        (Some(Action::CancelClaim(a)),Some(Preview::CancelClaim(r)))=>cancel_matches(r,a,s),
        (Some(Action::Stop(a)),Some(Preview::Stop(r)))=>stop_matches(r,a,s,guard),
        _=>false
    }
}
pub(crate) fn valid_result_review(req:&NativeResidentControlRequest,v:&NativeResidentControlResult,review:&ReviewNativeResidentAction)->bool{
    if !valid_review(req,review){return false}
    match (req.action.as_ref(),v.outcome.as_ref(),review.preview.as_ref()){
        (Some(Action::Launch(a)),Some(Outcome::Launched(r)),Some(Preview::Association(_)))=>a.selection.as_ref().is_some_and(|s|s.task_id==r.task_id)&&uuid(&r.attempt_id),
        (Some(Action::Renew(a)),Some(Outcome::Renewed(r)),Some(Preview::Association(_)))=>a.selection.as_ref().is_some_and(|s|s.task_id==r.task_id&&r.task_revision>s.expected_task_revision),
        (Some(Action::DoiSource(a)),Some(Outcome::DoiAttached(r)),Some(Preview::Doi(_)))=>a.scope==r.scope&&a.provider==r.provider,
        (Some(Action::LocalOnly(a)),Some(Outcome::LocalOnly(r)),Some(Preview::LocalOnly(_)))=>a==r,
        (Some(Action::QueueClaim(_)),Some(Outcome::ClaimQueued(r)),Some(Preview::Claim(c)))=>r.claim_id==c.claim_id&&r.claim_sha256==c.claim_sha256&&r.quote_sha256==c.quote_sha256,
        (Some(Action::CancelClaim(_)),Some(Outcome::ClaimCancelled(r)),Some(Preview::CancelClaim(c)))=>r.claim_id==c.claim_id&&r.claim_sha256==c.claim_sha256&&r.quote_sha256==c.quote_sha256,
        (Some(Action::Stop(a)),Some(Outcome::StopAccepted(r)),Some(Preview::Stop(_)))=>a==r,
        _=>false
    }
}

use litshop_core::{AgentSourceLocator,AgentSourceSelection,literature_validation::ResearchValidationActor};
use litshop_plugins::pdf_region_wire::PdfRegionArgs;
use litshop_research::{
    claim_assessment::{ClaimAssessmentRecord,ClaimEffectiveStatus,ClaimGrade,ClaimReview,ClaimSource},
    reviewed_doi_source::DoiSourceReview,
    study_project::StudyProject,
    study_runner::{NativeResidentChoice,NativeResidentDoiProvider as DomainProvider,NativeResidentLaunchReview,NativeResidentOwnerPhase,NativeResidentOwnerView,NativeResidentReferenceChoice,NativeResidentRenewalReview,StudyRunner},
};
fn wire_actor(a:&ResearchValidationActor)->NativeResidentActor{NativeResidentActor{project_id:a.project_id.clone(),project_generation:a.project_generation,task_id:a.task_id.clone(),attempt_id:a.attempt_id.clone(),session_epoch:a.session_epoch.clone(),coordinator_epoch:a.coordinator_epoch.clone()}}
fn wire_ref(r:&NativeResidentReferenceChoice)->NativeResidentReference{NativeResidentReference{reference_id:r.reference_id.clone(),title:r.title.clone(),unit_id:r.unit_id.clone(),unit_revision:r.revision,manifest_sha256:r.manifest_sha256.clone()}}
fn wire_choice(t:&NativeResidentChoice)->NativeResidentTaskChoice{NativeResidentTaskChoice{task_id:t.task_id.clone(),task_revision:t.task_revision,title:t.title.clone(),profile_name:t.profile_name.clone(),can_launch:!t.renewal_required,can_renew:t.can_renew,reservation_rebind:t.reservation_rebind}}
fn wire_provider(p:DomainProvider)->Wire<i32>{Ok(match p{DomainProvider::Crossref=>NativeResidentDoiProvider::Crossref,DomainProvider::Datacite=>NativeResidentDoiProvider::Datacite,_=>return Err(denied())}as i32)}
fn domain_provider(p:i32)->Wire<DomainProvider>{match NativeResidentDoiProvider::try_from(p){Ok(NativeResidentDoiProvider::Crossref)=>Ok(DomainProvider::Crossref),Ok(NativeResidentDoiProvider::Datacite)=>Ok(DomainProvider::Datacite),_=>Err(invalid())}}
fn wire_live(v:&NativeResidentOwnerView)->Wire<NativeResidentLive>{
    let phase=match v.phase{NativeResidentOwnerPhase::Opening=>NativeResidentPhase::Opening,NativeResidentOwnerPhase::Idle=>NativeResidentPhase::Idle,NativeResidentOwnerPhase::NeedsSourceReview=>NativeResidentPhase::NeedsSourceReview,NativeResidentOwnerPhase::Working=>NativeResidentPhase::Working,NativeResidentOwnerPhase::Blocked=>NativeResidentPhase::Blocked,NativeResidentOwnerPhase::Stopped=>NativeResidentPhase::Stopped,NativeResidentOwnerPhase::Stopping=>NativeResidentPhase::Stopping,NativeResidentOwnerPhase::StartupFailed=>NativeResidentPhase::StartupFailed};
    Ok(NativeResidentLive{task_id:v.task_id.clone(),task_revision:v.task_revision,title:v.title.clone(),attempt_id:v.attempt_id.clone(),actor:v.actor.as_ref().map(wire_actor),phase:phase as i32,references:v.references.iter().map(wire_ref).collect(),association_revision:v.association_revision.clone(),doi_provider:v.provider.map(wire_provider).transpose()?.unwrap_or_default(),local_only:v.local_only})
}
fn wire_claim(r:&ClaimAssessmentRecord,current:Option<&ResearchValidationActor>)->NativeResidentClaimSummary{
    let state=match r.effective_status(current){ClaimEffectiveStatus::Pending=>NativeResidentClaimState::Pending,ClaimEffectiveStatus::Running=>NativeResidentClaimState::Running,ClaimEffectiveStatus::Assessed=>NativeResidentClaimState::Assessed,ClaimEffectiveStatus::Unassessed=>NativeResidentClaimState::Unassessed};
    let grade=match r.grade(){ClaimGrade::Supported=>NativeResidentClaimGrade::Supported,ClaimGrade::Partial=>NativeResidentClaimGrade::Partial,ClaimGrade::Contradicted=>NativeResidentClaimGrade::Contradicted,ClaimGrade::Insufficient=>NativeResidentClaimGrade::Insufficient,ClaimGrade::Unassessed=>NativeResidentClaimGrade::Unassessed};
    NativeResidentClaimSummary{claim_id:r.request.id.clone(),created_sequence:r.created_seq,updated_sequence:r.updated_seq,approval_actor:Some(wire_actor(&r.request.approval_actor)),reference_id:r.request.reference_id.clone(),claim_sha256:r.request.claim_sha256.clone(),quote_sha256:r.request.quote_sha256.clone(),state:state as i32,grade:grade as i32}
}
fn domain_source(s:&NativeResidentClaimSource)->Wire<ClaimSource>{
    use native_resident_claim_source::Locator;
    if !source(s){return Err(invalid())}
    match s.locator.as_ref(){
        Some(Locator::Plaintext(p))=>Ok(ClaimSource::Plaintext{selection:AgentSourceSelection{unit_id:s.unit_id.clone(),revision:s.unit_revision,locator:AgentSourceLocator::AttachmentUtf8{attachment_id:s.attachment_id.clone(),version:s.attachment_version,sha256:s.attachment_sha256.clone()},offset:p.byte_offset,length:p.byte_length}}),
        Some(Locator::PdfRegion(p))=>Ok(ClaimSource::PdfRegion{selection:PdfRegionArgs{id:s.unit_id.clone(),expected_revision:s.unit_revision,attachment_id:s.attachment_id.clone(),version:s.attachment_version,sha256:s.attachment_sha256.clone(),page:p.page,rect_ppm:p.rect_ppm.clone().try_into().map_err(|_|invalid())?}}),
        _=>Err(invalid())
    }
}
fn matches_actor(v:&NativeResidentLive,a:&NativeResidentActorScope)->bool{
    v.actor.is_some()&&v.actor==a.actor&&v.association_revision.as_ref()==Some(&a.association_revision)&&!matches!(NativeResidentPhase::try_from(v.phase),Ok(NativeResidentPhase::Opening|NativeResidentPhase::Blocked|NativeResidentPhase::Stopped|NativeResidentPhase::Stopping|NativeResidentPhase::StartupFailed))
}
fn current_live(runner:&StudyRunner,project:&StudyProject,scope:&NativeResearchScope)->Wire<NativeResidentOwnerView>{
    runner.native_resident_owner_view(project).map_err(|_|stale())?.filter(|v|v.project_id==scope.project_id&&v.project_generation==scope.project_generation).ok_or_else(stale)
}
fn require_actor(runner:&StudyRunner,project:&StudyProject,scope:&NativeResearchScope,a:&NativeResidentActorScope)->Wire<NativeResidentOwnerView>{
    let v=current_live(runner,project,scope)?;
    if !matches_actor(&wire_live(&v)?,a){return Err(stale())}Ok(v)
}
fn witnessed_selection(view:&NativeResidentView,eligible:&BTreeSet<String>,s:&NativeResidentSelection,launch:bool)->Wire<NativeResidentTaskChoice>{
    if view.coordinator_epoch.as_ref()!=Some(&s.coordinator_epoch)||!s.reference_ids.iter().all(|id|eligible.contains(id)){return Err(stale())}
    view.task_choices.iter().find(|t|t.task_id==s.task_id&&t.task_revision==s.expected_task_revision&&if launch{t.can_launch}else{t.can_renew}).cloned().ok_or_else(stale)
}
fn current_claim(runner:&StudyRunner,project:&StudyProject,current:&NativeResidentOwnerView,expected:&NativeResidentClaimSummary)->Wire<NativeResidentClaimSummary>{
    let record=runner.native_claim_history(project,expected.created_sequence.saturating_sub(1),1).map_err(|_|stale())?.into_iter().next().filter(|r|r.request.id==expected.claim_id).ok_or_else(stale)?;
    let actual=wire_claim(&record,current.actor.as_ref());
    if &actual!=expected{return Err(stale())}Ok(actual)
}
enum Effect{
    Launch(NativeResidentLaunchReview),Renew(NativeResidentRenewalReview),Doi(DoiSourceReview),LocalOnly(NativeResidentActorScope),
    Claim(ClaimReview,NativeResidentActorScope),Cancel(NativeResidentClaimSummary,NativeResidentActorScope),Stop(NativeResidentOwnerView)
}
pub(crate) struct PreparedResident{pub challenge:ReviewNativeResidentAction,effect:Effect}
struct ResidentWitness{wire:NativeResidentView,eligible:BTreeSet<String>}
#[derive(Default)]
pub(crate) struct ResidentLane{enabled:bool,view:Option<ResidentWitness>}
impl ResidentLane{
    pub(crate) fn enable(&mut self,v:bool){self.enabled=v;self.view=None;}
    pub(crate) fn enabled(&self)->bool{self.enabled}
    pub(crate) fn view(&mut self,project:&StudyProject,runner:&StudyRunner,req:NativeResidentViewRequest,guard:&ResultGuard)->Wire<NativeResidentView>{
        self.view=None;if !self.enabled{return Err(unavailable())}
        let scope=req.scope.as_ref().filter(|s|scope_main(s)).ok_or_else(invalid)?;
        let limit=reference_limit(&req);if req.claim_limit>32||limit>256{return Err(invalid())}
        let coordinator_epoch=if runner.faulted(){None}else{runner.native_resident_coordinator_epoch(project).map_err(|_|stale())?};
        let domain_live=runner.native_resident_owner_view(project).map_err(|_|stale())?;
        if domain_live.as_ref().is_some_and(|l|l.project_id!=scope.project_id||l.project_generation!=scope.project_generation){return Err(stale())}
        let choices=if runner.faulted()||coordinator_epoch.is_none(){vec![]}else{runner.native_resident_choices(project).map_err(|_|stale())?};
        let eligible=runner.native_resident_references(project).map_err(|_|stale())?;
        if choices.len()>64||eligible.len()>4096{return Err(oversized())}
        let total=eligible.len();let after=req.reference_offset as usize;if after>total{return Err(invalid())}let end=total.min(after.saturating_add(limit));
        let eligible_ids=eligible.iter().map(|r|r.reference_id.clone()).collect::<BTreeSet<_>>();if eligible_ids.len()!=total||eligible_ids.iter().any(|id|!uuid(id)){return Err(denied())}
        // Persisted first-launch reservation is separate from an observed
        // live attempt and from currently eligible launch/rebind choices.
        let reservation=if let Some(progress)=runner.native_coordinator_progress().map_err(|_|stale())?{
            if progress.project_id!=scope.project_id{return Err(stale())}
            if let Some(r)=progress.resident_reservation.filter(|_|progress.resident_verifier.is_none()){
                let task=runner.snapshot().map_err(|_|stale())?.tasks.into_iter().find(|t|t.id==r.task_id&&t.revision==r.task_revision).ok_or_else(stale)?;
                Some(NativeResidentReservationSummary{task_id:task.id,task_revision:task.revision,title:task.title})
            }else{None}
        }else{None};
        let mut response=NativeResidentView{scope:Some(scope.clone()),view_id:id(),task_choices:choices.iter().map(wire_choice).collect(),
            eligible_references:eligible[after..end].iter().map(wire_ref).collect(),live:domain_live.as_ref().map(wire_live).transpose()?,claims:vec![],next_claim_after:None,scheduler_available:!runner.faulted(),coordinator_epoch,eligible_reference_total:total as u32,next_reference_offset:(end<total).then_some(end as u32),reservation};
        if req.claim_limit>0{
            let limit=req.claim_limit as usize;let rows=runner.native_claim_history(project,req.claim_after_sequence,limit+1).map_err(|_|stale())?;
            response.next_claim_after=if rows.len()>limit{rows.get(limit-1).map(|r|r.created_seq)}else{None};
            response.claims=rows.into_iter().take(limit).map(|r|wire_claim(&r,domain_live.as_ref().and_then(|l|l.actor.as_ref()))).collect();
        }
        if !refs(&response.eligible_references,false,guard)||response.live.as_ref().is_some_and(|v|!live(v,scope,guard))||response.task_choices.iter().any(|t|!task(t,guard))||!reservation_view(&response,guard)||!valid_view(&req,&response){return Err(denied())}
        if response.encoded_len()+128>MAX_FRAME_BYTES{return Err(oversized())}
        self.view=Some(ResidentWitness{wire:response.clone(),eligible:eligible_ids});Ok(response)
    }
    pub(crate) fn prepare(&mut self,project:&StudyProject,runner:&mut StudyRunner,request:NativeResidentControlRequest,guard:&ResultGuard)->Wire<PreparedResident>{
        if !self.enabled||runner.faulted(){return Err(unavailable())}
        let view=self.view.take();if !valid_action(&request,guard){return Err(invalid())}
        let witness=view.filter(|v|v.wire.scope==request.scope&&v.wire.view_id==request.view_id&&v.wire.scheduler_available).ok_or_else(stale)?;let view=witness.wire;
        let scope=request.scope.as_ref().unwrap();
        let (effect,preview)=match request.action.as_ref().unwrap(){
            Action::Launch(a)=>{
                let s=a.selection.as_ref().unwrap();let choice=witnessed_selection(&view,&witness.eligible,s,true)?;
                let r=runner.prepare_native_resident_launch(project,&s.task_id,s.expected_task_revision,s.reference_ids.clone(),a.allow_profile_auth).map_err(|_|stale())?;
                if r.project_id()!=scope.project_id||r.project_generation()!=scope.project_generation||r.coordinator_epoch()!=s.coordinator_epoch||r.task().id!=choice.task_id||r.task().revision!=choice.task_revision||r.task().title!=choice.title||r.launch().profile().name!=choice.profile_name{return Err(stale())}
                let preview=NativeResidentAssociationReview{task:Some(choice),association_revision:r.association_revision().into(),references:r.references().iter().map(wire_ref).collect(),coordinator_epoch:r.coordinator_epoch().into(),launch:Some(crate::native_research_owner::profile_config(r.launch(),project.root()).map_err(|_|denied())?),reviewed_prompt:Some(r.prompt().into()),reservation_rebind:false};
                (Effect::Launch(r),Preview::Association(preview))
            },
            Action::Renew(a)=>{
                let s=a.selection.as_ref().unwrap();let choice=witnessed_selection(&view,&witness.eligible,s,false)?;
                if a.reservation_rebind!=choice.reservation_rebind||a.reservation_rebind&&!s.reference_ids.is_empty(){return Err(stale())}
                let r=runner.prepare_native_resident_renewal(project,s.reference_ids.clone()).map_err(|_|stale())?;
                if r.project_id()!=scope.project_id||r.project_generation()!=scope.project_generation||r.coordinator_epoch()!=s.coordinator_epoch||wire_choice(r.task())!=choice||r.is_reservation_rebind()!=a.reservation_rebind{return Err(stale())}
                let preview=NativeResidentAssociationReview{task:Some(choice),association_revision:r.association_revision().into(),references:r.references().iter().map(wire_ref).collect(),coordinator_epoch:r.coordinator_epoch().into(),launch:None,reviewed_prompt:None,reservation_rebind:r.is_reservation_rebind()};
                (Effect::Renew(r),Preview::Association(preview))
            },
            Action::DoiSource(a)=>{
                let actor=a.scope.as_ref().unwrap();if !view.live.as_ref().is_some_and(|v|matches_actor(v,actor)&&v.phase==NativeResidentPhase::NeedsSourceReview as i32&&!v.local_only&&v.doi_provider==0){return Err(stale())}
                require_actor(runner,project,scope,actor)?;
                let r=runner.prepare_native_resident_doi_review(domain_provider(a.provider)?).map_err(|_|stale())?;
                if actor.actor.as_ref()!=Some(&wire_actor(r.actor()))||r.association_revision()!=actor.association_revision{return Err(stale())}
                let preview=NativeResidentDoiReview{scope:Some(actor.clone()),provider:wire_provider(r.provider())?,route_summary:r.route_summary(),canonical_dois:r.reviewed_dois().map(str::to_owned).collect(),disclosure:r.disclosure().into()};
                (Effect::Doi(r),Preview::Doi(preview))
            },
            Action::LocalOnly(a)=>{
                if !view.live.as_ref().is_some_and(|v|matches_actor(v,a)&&!v.local_only&&v.doi_provider==0){return Err(stale())}
                let current=require_actor(runner,project,scope,a)?;if current.local_only||current.provider.is_some(){return Err(stale())}
                (Effect::LocalOnly(a.clone()),Preview::LocalOnly(a.clone()))
            },
            Action::QueueClaim(a)=>{
                let actor=a.scope.as_ref().unwrap();if !view.live.as_ref().is_some_and(|v|matches_actor(v,actor)&&v.references.iter().any(|r|r.reference_id==a.reference_id)){return Err(stale())}
                let current=require_actor(runner,project,scope,actor)?;
                let reference=current.references.iter().find(|r|r.reference_id==a.reference_id).map(wire_ref).ok_or_else(stale)?;
                let r=runner.prepare_native_claim_review(&a.reference_id,domain_source(a.source.as_ref().unwrap())?,&a.selected_quote,a.claim.clone(),a.supersedes.clone()).map_err(|_|stale())?;
                let c=r.request();
                if actor.actor.as_ref()!=Some(&wire_actor(&c.approval_actor))||reference.manifest_sha256.as_deref()!=Some(c.source_key.manifest_sha256.as_str())||reference.unit_id!=c.source_key.unit_id||reference.unit_revision!=c.source_key.revision{return Err(stale())}
                let preview=NativeResidentClaimReview{scope:Some(actor.clone()),claim_id:c.id.clone(),reference:Some(reference),claim_sha256:c.claim_sha256.clone(),quote_sha256:c.quote_sha256.clone()};
                (Effect::Claim(r,actor.clone()),Preview::Claim(preview))
            },
            Action::CancelClaim(a)=>{
                let actor=a.scope.as_ref().unwrap();if !view.live.as_ref().is_some_and(|v|matches_actor(v,actor)){return Err(stale())}
                let claim=view.claims.iter().find(|c|cancel_matches(c,a,scope)).ok_or_else(stale)?;
                let current=require_actor(runner,project,scope,actor)?;let actual=current_claim(runner,project,&current,claim)?;
                (Effect::Cancel(actual.clone(),actor.clone()),Preview::CancelClaim(actual))
            },
            Action::Stop(a)=>{
                if !view.live.as_ref().is_some_and(|v|stop_matches(v,a,scope,guard)){return Err(stale())}
                let current=current_live(runner,project,scope)?;let w=wire_live(&current)?;
                if !stop_matches(&w,a,scope,guard){return Err(stale())}
                (Effect::Stop(current),Preview::Stop(w))
            },
        };
        let mut challenge=ReviewNativeResidentAction{review_id:id(),request_sha256:digest(&request),review_sha256:String::new(),request:Some(request.clone()),preview:Some(preview)};
        challenge.review_sha256=review_digest(&challenge);
        if !valid_review_with_guard(&request,&challenge,guard)||challenge.encoded_len()+128>MAX_FRAME_BYTES{return Err(denied())}
        Ok(PreparedResident{challenge,effect})
    }
    pub(crate) fn finish(&mut self,project:&StudyProject,runner:&mut StudyRunner,prepared:PreparedResident,decision:NativeResidentActionDecision,guard:&ResultGuard)->Wire<NativeResidentControlResult>{
        if !self.enabled||runner.faulted(){return Err(unavailable())}
        let challenge=prepared.challenge;
        if !decision.approved||decision.review_id!=challenge.review_id||decision.request_sha256!=challenge.request_sha256||decision.review_sha256!=challenge.review_sha256{return Err(denied())}
        let request=challenge.request.as_ref().ok_or_else(invalid)?;
        let scope=request.scope.as_ref().ok_or_else(invalid)?;
        if !valid_review_with_guard(request,&challenge,guard){return Err(denied())}
        let result=match (prepared.effect,request.action.as_ref().unwrap(),challenge.preview.as_ref().unwrap()){
            (Effect::Launch(r),Action::Launch(a),Preview::Association(_))=>{
                let task_id=a.selection.as_ref().unwrap().task_id.clone();
                let attempt_id=runner.start_native_resident_launch(r,true).map_err(|_|uncertain())?;
                Outcome::Launched(NativeResidentLaunchReceipt{task_id,attempt_id})
            },
            (Effect::Renew(r),Action::Renew(a),Preview::Association(_))=>{
                let task_id=runner.approve_native_resident_renewal(r,true).map_err(|_|uncertain())?;
                if task_id!=a.selection.as_ref().unwrap().task_id{return Err(uncertain())}
                let task_revision=runner.snapshot().map_err(|_|uncertain())?.tasks.into_iter().find(|t|t.id==task_id).ok_or_else(uncertain)?.revision;
                Outcome::Renewed(NativeResidentRenewReceipt{task_id,task_revision})
            },
            (Effect::Doi(r),Action::DoiSource(a),Preview::Doi(_))=>{
                let actor=a.scope.as_ref().unwrap();require_actor(runner,project,scope,actor)?;
                runner.approve_native_resident_doi_review(r,true).map_err(|_|uncertain())?;
                Outcome::DoiAttached(NativeResidentDoiReceipt{scope:Some(actor.clone()),provider:a.provider})
            },
            (Effect::LocalOnly(actor),Action::LocalOnly(_),Preview::LocalOnly(_))=>{
                let current=require_actor(runner,project,scope,&actor)?;if current.local_only||current.provider.is_some(){return Err(stale())}
                runner.enable_native_resident_local_only(true).map_err(|_|uncertain())?;
                Outcome::LocalOnly(actor)
            },
            (Effect::Claim(review,actor),Action::QueueClaim(_),Preview::Claim(c))=>{
                require_actor(runner,project,scope,&actor)?;
                let id=runner.enqueue_native_claim_review(review,true).map_err(|_|uncertain())?;
                Outcome::ClaimQueued(NativeResidentClaimReceipt{claim_id:id,claim_sha256:c.claim_sha256.clone(),quote_sha256:c.quote_sha256.clone()})
            },
            (Effect::Cancel(c,actor),Action::CancelClaim(_),Preview::CancelClaim(_))=>{
                let current=require_actor(runner,project,scope,&actor)?;current_claim(runner,project,&current,&c)?;
                runner.cancel_native_pending_claim_exact(&c.claim_id,current.actor.as_ref().ok_or_else(stale)?,true).map_err(|_|uncertain())?;
                Outcome::ClaimCancelled(NativeResidentClaimReceipt{claim_id:c.claim_id,claim_sha256:c.claim_sha256,quote_sha256:c.quote_sha256})
            },
            (Effect::Stop(expected),Action::Stop(a),Preview::Stop(_))=>{
                let current=current_live(runner,project,scope)?;
                if !stop_matches(&wire_live(&current)?,a,scope,guard)||current.actor!=expected.actor||current.association_revision!=expected.association_revision{return Err(stale())}
                runner.stop_native_resident_exact(project,&expected,true).map_err(|_|uncertain())?;
                Outcome::StopAccepted(a.clone())
            },_=>return Err(denied())
        };
        let result=NativeResidentControlResult{outcome:Some(result)};
        if !valid_result_review(request,&result,&challenge){return Err(uncertain())}Ok(result)
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    fn scope()->NativeResearchScope{NativeResearchScope{owner_session:id(),project_id:id(),project_generation:1,target:NativeResearchTarget::Main as i32,task_id:None,task_revision:None}}
    fn seal(request:NativeResidentControlRequest,preview:Preview)->ReviewNativeResidentAction{
        let mut r=ReviewNativeResidentAction{review_id:id(),request_sha256:digest(&request),review_sha256:String::new(),request:Some(request),preview:Some(preview)};r.review_sha256=review_digest(&r);r
    }
    #[test]
    fn native_resident_reference_pages_cannot_hide_or_fabricate_continuation(){
        let s=scope();let req=NativeResidentViewRequest{scope:Some(s.clone()),claim_after_sequence:0,claim_limit:0,reference_offset:128,reference_limit:64};
        let row=||NativeResidentReference{reference_id:id(),unit_id:id(),unit_revision:1,title:"Fixture".into(),manifest_sha256:None};
        let mut view=NativeResidentView{scope:Some(s),view_id:id(),eligible_reference_total:194,eligible_references:(0..64).map(|_|row()).collect(),next_reference_offset:Some(192),scheduler_available:true,..Default::default()};
        assert!(valid_view(&req,&view));view.next_reference_offset=None;assert!(!valid_view(&req,&view));view.next_reference_offset=Some(192);
        view.eligible_references[0].manifest_sha256=Some("a".repeat(64));assert!(!valid_view(&req,&view),"Unreviewed eligible display must not fabricate a reviewed digest");
    }
    #[test]
    fn reservation_rebind_requires_explicit_actor_only_request_and_matching_durable_view(){
        let s=scope();let epoch=id();let task_id=id();
        let t=NativeResidentTaskChoice{task_id:task_id.clone(),task_revision:3,title:"Reserved verifier".into(),profile_name:"Verifier".into(),can_launch:false,can_renew:true,reservation_rebind:true};
        let selection=NativeResidentSelection{task_id:task_id.clone(),expected_task_revision:3,reference_ids:vec![],coordinator_epoch:epoch.clone()};
        let mut request=NativeResidentControlRequest{scope:Some(s.clone()),view_id:id(),action:Some(Action::Renew(NativeResidentRenew{selection:Some(selection.clone()),reservation_rebind:true}))};
        let preview=NativeResidentAssociationReview{task:Some(t.clone()),association_revision:"b".repeat(64),references:vec![],coordinator_epoch:epoch.clone(),launch:None,reviewed_prompt:None,reservation_rebind:true};
        let sealed=seal(request.clone(),Preview::Association(preview.clone()));assert!(valid_review(&request,&sealed));
        let mut wrong=preview.clone();wrong.reservation_rebind=false;
        assert!(!valid_review(&request,&seal(request.clone(),Preview::Association(wrong))),"Rehashed changed preview intent must not pass");
        request.action=Some(Action::Renew(NativeResidentRenew{selection:Some(selection.clone()),reservation_rebind:false}));
        assert!(!valid_review(&request,&seal(request.clone(),Preview::Association(preview.clone()))),"Old normal renewal cannot become actor rebind");
        let mut nonempty=selection;nonempty.reference_ids.push(id());
        request.action=Some(Action::Renew(NativeResidentRenew{selection:Some(nonempty),reservation_rebind:true}));
        assert!(!valid_review(&request,&seal(request.clone(),Preview::Association(preview))),"Actor rebind must not include source references");
        let req=NativeResidentViewRequest{scope:Some(s.clone()),claim_after_sequence:0,claim_limit:0,reference_offset:0,reference_limit:64};
        let mut view=NativeResidentView{scope:Some(s),view_id:id(),task_choices:vec![t],coordinator_epoch:Some(epoch),scheduler_available:true,
            reservation:Some(NativeResidentReservationSummary{task_id,task_revision:3,title:"Reserved verifier".into()}),..Default::default()};
        assert!(valid_view(&req,&view));let summary=view.reservation.take().unwrap();assert!(!valid_view(&req,&view));
        view.reservation=Some(summary);view.reservation.as_mut().unwrap().task_revision+=1;assert!(!valid_view(&req,&view));
        view.reservation.as_mut().unwrap().task_revision-=1;view.task_choices.clear();view.coordinator_epoch=None;
        assert!(valid_view(&req,&view),"Durable reservation is visible without a live Coordinator");
        // The shared host matcher must also guard the persisted title when
        // no live Coordinator/eligible task choice is available to check it.
        let guard=ResultGuard::default();
        guard.replace_matcher(std::sync::Arc::new(|b|b==b"Reserved verifier"));
        assert!(!reservation_view(&view,&guard));
    }
    #[test]
    fn native_resident_review_cannot_hide_profile_auth_or_change_doi_disclosure(){
        let s=scope();let task_id=id();let coordinator_epoch=id();
        let selection=NativeResidentSelection{task_id:task_id.clone(),expected_task_revision:1,reference_ids:vec![],coordinator_epoch:coordinator_epoch.clone()};
        let mut request=NativeResidentControlRequest{scope:Some(s.clone()),view_id:id(),action:Some(Action::Launch(NativeResidentLaunch{selection:Some(selection.clone()),allow_profile_auth:false}))};
        let launch=NativeIndependentLaunchDetails{profile_name:"Verifier fixture".into(),profile_revision:1,program:"/usr/bin/python3".into(),executable_sha256:"a".repeat(64),workspace:"/project".into(),network_summary:"Direct".into(),environment_refs:vec!["TOKEN".into()],persistent_auth_home:true,timeout_seconds:10,..Default::default()};
        let preview=Preview::Association(NativeResidentAssociationReview{task:Some(NativeResidentTaskChoice{task_id:task_id.clone(),task_revision:1,title:"Verifier fixture".into(),profile_name:"Verifier fixture".into(),can_launch:true,can_renew:false,reservation_rebind:false}),association_revision:"b".repeat(64),references:vec![],coordinator_epoch:coordinator_epoch.clone(),launch:Some(launch),reviewed_prompt:Some("Verify selected evidence".into()),reservation_rebind:false});
        let r=seal(request.clone(),preview.clone());assert!(!valid_review(&request,&r),"Authentication wasn't selected");
        request.action=Some(Action::Launch(NativeResidentLaunch{selection:Some(selection),allow_profile_auth:true}));let r=seal(request.clone(),preview);assert!(valid_review(&request,&r));
        let actor=NativeResidentActorScope{actor:Some(NativeResidentActor{project_id:s.project_id.clone(),project_generation:s.project_generation,task_id,attempt_id:id(),session_epoch:id(),coordinator_epoch}),association_revision:"c".repeat(64)};
        let request=NativeResidentControlRequest{scope:Some(s),view_id:id(),action:Some(Action::DoiSource(NativeResidentDoiSource{scope:Some(actor.clone()),provider:NativeResidentDoiProvider::Crossref as i32}))};
        let mut d=NativeResidentDoiReview{scope:Some(actor),provider:NativeResidentDoiProvider::Crossref as i32,route_summary:"Direct".into(),canonical_dois:vec!["10.1234/example".into()],disclosure:DOI_DISCLOSURE.into()};
        let r=seal(request.clone(),Preview::Doi(d.clone()));assert!(valid_review(&request,&r));
        d.disclosure="No external data sent".into();let r=seal(request.clone(),Preview::Doi(d));assert!(!valid_review(&request,&r),"Rehashing altered disclosure is not valid review");
    }
}
