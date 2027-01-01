//! Native owner-only /newtask: one exact reverse review and one scheduler
//! receipt. The sole held StudyRunner owns eligibility and atomic mutation.
use crate::*;
use litshop_plugins::{execution_result_guard::ResultGuard,lifecycle_wire::TaskDescriptor};
use litshop_research::{study_project::ReferenceStatus,study_runner::NativeTaskReplacementReview,study_scheduler::{EvidenceLocator,HandoffArtifact,HandoffReference,ReplacementTaskView,TaskReplacementDraft,TaskReplacementReceipt}};
use prost::Message;
use sha2::{Digest,Sha256};
use std::collections::BTreeSet;
use uuid::Uuid;
type Wire<T>=std::result::Result<T,RpcError>;
pub(crate) fn unavailable()->RpcError{RpcError::new(-32168,"Native task replacement unavailable")}
pub(crate) fn stale()->RpcError{RpcError::new(-32169,"Task replacement scope changed; reload")}
pub(crate) fn denied()->RpcError{RpcError::new(-32170,"Exact native task replacement review denied")}
pub(crate) fn uncertain()->RpcError{RpcError::new(-32171,"Task replacement outcome not confirmed; reload history before any new request")}
fn invalid()->RpcError{RpcError::new(-32602,"Invalid task replacement request")}
fn uuid(v:&str)->bool{Uuid::parse_str(v).is_ok_and(|u|!u.is_nil()&&u.to_string()==v)}
fn v4(v:&str)->bool{uuid(v)&&Uuid::parse_str(v).is_ok_and(|u|u.get_version_num()==4)}
fn sha(v:&str)->bool{v.len()==64&&v.bytes().all(|b|b.is_ascii_digit()||matches!(b,b'a'..=b'f'))}
fn digest(v:&impl Message)->String{format!("{:x}",Sha256::digest(v.encode_to_vec()))}
fn review_digest(v:&ReviewNativeTaskReplacement)->String{let mut r=v.clone();r.review_sha256.clear();digest(&r)}
fn text(v:&str,max:usize,multi:bool,guard:&ResultGuard)->bool{
    !v.trim().is_empty()&&v.len()<=max&&!v.chars().any(|c|c.is_control()&&!(multi&&matches!(c,'\t'|'\r'|'\n')))&&guard.check_bytes(v.as_bytes()).is_ok()
}
fn plain(v:&str,max:usize,guard:&ResultGuard)->bool{text(v,max,false,guard)&&v.trim()==v}
fn title(v:&str,guard:&ResultGuard)->bool{
    TaskDescriptor{title:v.into(),summary:"Review".into()}.validate().is_ok()&&guard.check_bytes(v.as_bytes()).is_ok()
}
fn terminal(v:i32)->bool{matches!(ResearchTaskStatus::try_from(v),Ok(ResearchTaskStatus::Succeeded|ResearchTaskStatus::Failed|ResearchTaskStatus::Cancelled|ResearchTaskStatus::Interrupted))}
fn distinct<'a>(values:impl Iterator<Item=&'a str>)->bool{let mut seen=BTreeSet::new();values.into_iter().all(|v|seen.insert(v))}
fn relative(v:&str,guard:&ResultGuard)->bool{text(v,4096,false,guard)&&!v.contains(['\\',':'])&&v.split('/').all(|s|!s.is_empty()&&s!="."&&s!="..")}
fn valid_draft(d:&NativeTaskReplacementDraft,g:&ResultGuard)->bool{
    title(&d.title,g)&&text(&d.prompt,16*1024,true,g)&&plain(&d.reason,1024,g)&&plain(&d.summary,512,g)&&d.summary.chars().count()<=128
        &&d.references.len()<=16&&d.artifacts.len()<=16&&distinct(d.references.iter().map(|r|r.reference_id.as_str()))&&distinct(d.artifacts.iter().map(|r|r.relative_path.as_str()))
        &&d.references.iter().all(|r|uuid(&r.reference_id)&&r.reference_generation>0&&uuid(&r.unit_id)&&r.unit_revision>0
            &&matches!(ResearchHandoffReferenceStatus::try_from(r.status),Ok(ResearchHandoffReferenceStatus::Attached|ResearchHandoffReferenceStatus::Missing|ResearchHandoffReferenceStatus::Detached))
            &&r.doi.as_ref().is_none_or(|v|plain(v,1024,g))&&r.locator.as_ref().is_none_or(|v|match v{research_handoff_reference::Locator::PdfPage(p)=>*p>0,research_handoff_reference::Locator::SectionTitle(t)=>plain(t,512,g)}))
        &&d.artifacts.iter().all(|a|relative(&a.relative_path,g)&&sha(&a.sha256))
}
fn valid_request(req:&NativeTaskReplacementRequest,g:&ResultGuard)->bool{
    req.scope.as_ref().is_some_and(|s|s.target==NativeResearchTarget::Manual as i32&&uuid(&s.owner_session)&&uuid(&s.project_id)&&s.project_generation>0&&s.task_id.as_ref().is_some_and(|v|uuid(v))&&s.task_revision.is_some_and(|v|v>0))
        &&uuid(&req.view_id)&&req.expected_revision>0&&req.session_epoch.as_ref().is_none_or(|v|uuid(v))&&req.active_turn.is_none()&&req.draft.as_ref().is_some_and(|v|valid_draft(v,g))
}
pub(crate) fn draft(req:&NativeTaskReplacementRequest,g:&ResultGuard)->Wire<TaskReplacementDraft>{
    if !valid_request(req,g){return Err(invalid())}
    let d=req.draft.as_ref().ok_or_else(invalid)?;
    let references=d.references.iter().map(|r|Ok(HandoffReference{
        reference_id:r.reference_id.clone(),reference_generation:r.reference_generation,unit_id:r.unit_id.clone(),unit_revision:r.unit_revision,
        status:match ResearchHandoffReferenceStatus::try_from(r.status){Ok(ResearchHandoffReferenceStatus::Attached)=>ReferenceStatus::Attached,Ok(ResearchHandoffReferenceStatus::Missing)=>ReferenceStatus::Missing,Ok(ResearchHandoffReferenceStatus::Detached)=>ReferenceStatus::Detached,_=>return Err(invalid())},
        doi:r.doi.clone(),locator:r.locator.as_ref().map(|l|match l{research_handoff_reference::Locator::PdfPage(page)=>EvidenceLocator::PdfPage{page:*page},research_handoff_reference::Locator::SectionTitle(title)=>EvidenceLocator::Section{title:title.clone()}})
    })).collect::<Wire<Vec<_>>>()?;
    Ok(TaskReplacementDraft{title:d.title.clone(),prompt:d.prompt.clone(),reason:d.reason.clone(),summary:d.summary.clone(),references,
        artifacts:d.artifacts.iter().map(|a|HandoffArtifact{relative_path:a.relative_path.clone(),sha256:a.sha256.clone()}).collect()})
}
fn task_view(t:&ReplacementTaskView)->NativeReplacementTaskView{
    NativeReplacementTaskView{task_id:t.id.clone(),revision:t.revision,authored_title:t.authored_title.clone(),permanent_title:t.permanent_title.clone(),status:crate::progress::task_status(t.status),result_usable:t.result_usable}
}
fn valid_task(t:&NativeReplacementTaskView,head:u64,g:&ResultGuard)->bool{
    uuid(&t.task_id)&&t.revision>0&&t.revision<=head&&text(&t.authored_title,512,false,g)&&t.permanent_title.as_ref().is_none_or(|v|title(v,g))
        &&ResearchTaskStatus::try_from(t.status).is_ok_and(|s|s!=ResearchTaskStatus::Unspecified)
}
pub(crate) fn valid_review(req:&NativeTaskReplacementRequest,v:&ReviewNativeTaskReplacement)->bool{valid_review_guarded(req,v,&ResultGuard::default())}
fn valid_review_guarded(req:&NativeTaskReplacementRequest,v:&ReviewNativeTaskReplacement,g:&ResultGuard)->bool{
    if !valid_request(req,g)||!v4(&v.review_id)||v.request.as_ref()!=Some(req)||v.request_sha256!=digest(req)||v.review_sha256!=review_digest(v){return false}
    let (Some(s),Some(d),Some(p))=(&req.scope,&req.draft,&v.preview)else{return false};
    let (Some(old),Some(role))=(&p.old_task,&p.role)else{return false};
    p.project_id==s.project_id&&p.project_generation==s.project_generation&&p.schedule_revision>0&&p.schedule_revision.checked_add(1).is_some()
        &&valid_task(old,p.schedule_revision,g)&&Some(old.task_id.as_str())==s.task_id.as_deref()&&Some(old.revision)==s.task_revision&&terminal(old.status)
        &&uuid(&p.old_attempt_id)&&v4(&p.new_task_id)&&p.new_task_id!=old.task_id&&v4(&p.handoff_id)&&p.handoff_id!=old.task_id&&p.handoff_id!=p.new_task_id
        &&p.new_title==d.title&&p.new_prompt==d.prompt&&p.reason==d.reason&&p.summary==d.summary&&p.references==d.references&&p.artifacts==d.artifacts
        &&role.project_id==s.project_id&&role.project_generation==s.project_generation&&uuid(&role.binding_id)&&role.binding_revision>0
        &&matches!(ResearchRole::try_from(role.role),Ok(ResearchRole::Executor|ResearchRole::Verifier|ResearchRole::Reviewer|ResearchRole::Writer|ResearchRole::Researcher))
        &&plain(&role.name,128,g)&&plain(&p.profile_name,256,g)
        &&p.dependencies.len()<=64&&distinct(p.dependencies.iter().map(|t|t.task_id.as_str()))&&p.dependencies.iter().all(|t|t.task_id!=old.task_id&&valid_task(t,p.schedule_revision,g))
        &&p.parent.as_ref().is_none_or(|t|t.task_id!=old.task_id&&valid_task(t,p.schedule_revision,g))
        &&p.remaining_todos.len()<=32&&distinct(p.remaining_todos.iter().map(|t|t.todo_id.as_str()))&&p.remaining_todos.iter().all(|t|
            uuid(&t.todo_id)&&t.revision>0&&t.revision<=p.schedule_revision&&text(&t.title,512,false,g)&&matches!(ResearchTodoStatus::try_from(t.status),Ok(ResearchTodoStatus::Pending|ResearchTodoStatus::Running)))
}
pub(crate) struct PreparedReplacement{pub challenge:ReviewNativeTaskReplacement,pub review:NativeTaskReplacementReview}
pub(crate) fn prepare(req:NativeTaskReplacementRequest,review:NativeTaskReplacementReview,g:&ResultGuard)->Wire<PreparedReplacement>{
    let p=review.preview();let handoff=crate::progress::handoff_detail(p.handoff.clone());
    let preview=NativeTaskReplacementPreview{project_id:p.project_id.clone(),project_generation:p.project_generation,schedule_revision:p.schedule_revision,graph_revision:p.graph_revision,
        old_task:Some(task_view(&p.old)),old_attempt_id:p.old_attempt_id.clone(),new_task_id:p.new_task_id.clone(),new_title:p.new_title.clone(),new_prompt:p.new_prompt.clone(),reason:p.reason.clone(),
        role:Some(crate::progress::coordinator_role(&p.role)),profile_name:review.profile_name().to_owned(),dependencies:p.dependencies.iter().map(task_view).collect(),parent:p.parent.as_ref().map(task_view),
        summary:p.handoff.summary.clone(),references:handoff.references,artifacts:handoff.artifacts,remaining_todos:p.remaining_todos.iter().map(|t|NativeReplacementTodoView{todo_id:t.id.clone(),revision:t.revision,title:t.title.clone(),status:crate::progress::todo_status(t.status)}).collect(),handoff_id:p.handoff_id.clone()};
    let mut challenge=ReviewNativeTaskReplacement{review_id:Uuid::new_v4().to_string(),request_sha256:digest(&req),review_sha256:String::new(),request:Some(req.clone()),preview:Some(preview)};
    challenge.review_sha256=review_digest(&challenge);
    if !valid_review_guarded(&req,&challenge,g)||challenge.encoded_len()+128>MAX_FRAME_BYTES{return Err(denied())}
    Ok(PreparedReplacement{challenge,review})
}
pub(crate) fn approved(prepared:&PreparedReplacement,d:&NativeTaskReplacementDecision,g:&ResultGuard)->bool{
    let c=&prepared.challenge;
    d.approved&&d.review_id==c.review_id&&d.request_sha256==c.request_sha256&&d.review_sha256==c.review_sha256
        &&c.request.as_ref().is_some_and(|r|valid_review_guarded(r,c,g))
}
pub(crate) fn valid_result_review(c:&ReviewNativeTaskReplacement,r:&NativeTaskReplacementResult)->bool{
    let Some(p)=c.preview.as_ref()else{return false};let Some(old)=p.old_task.as_ref()else{return false};
    r.applied&&r.review_sha256==c.review_sha256&&r.project_id==p.project_id&&r.project_generation==p.project_generation
        &&r.old_task_id==old.task_id&&r.old_revision==old.revision&&r.old_status==old.status&&r.old_attempt_id==p.old_attempt_id
        &&r.new_task_id==p.new_task_id&&r.handoff_id==p.handoff_id&&p.schedule_revision.checked_add(1)==Some(r.sequence)&&r.new_revision==r.sequence&&r.created_ms>0
}
pub(crate) fn result(c:&ReviewNativeTaskReplacement,r:TaskReplacementReceipt)->Wire<NativeTaskReplacementResult>{
    // Fields intentionally omitted from the compact result still belong to
    // the same exact approved durable receipt.
    if !c.preview.as_ref().is_some_and(|p|p.reason==r.reason&&p.role.as_ref()==Some(&crate::progress::coordinator_role(&r.role))){return Err(uncertain())}
    let response=NativeTaskReplacementResult{applied:true,review_sha256:c.review_sha256.clone(),project_id:r.project_id,project_generation:r.project_generation,
        old_task_id:r.old_task_id,old_revision:r.old_revision,old_status:crate::progress::task_status(r.old_status),old_attempt_id:r.old_attempt_id,new_task_id:r.new_task_id,new_revision:r.new_revision,handoff_id:r.handoff_id,sequence:r.sequence,created_ms:r.created_ms};
    if !valid_result_review(c,&response){return Err(uncertain())}Ok(response)
}
