//! Exact additive native Rules wire adapter. Domain authority remains the
//! already-held move-only native owner review. Never infer approval from a
//! request, cancellation key, read scope, or historical digest.
use crate::{native_owner_rules_write as lane,owner_rules_read as read,*};
use litshop_research::owner_rule_policy::{OwnerRuleEditFailure,OwnerRuleEditResult};
use prost::Message;
use sha2::{Digest,Sha256};
use anyhow::{Result,ensure};
use uuid::Uuid;

type Wire<T>=std::result::Result<T,RpcError>;
fn sha(v:&str)->bool{v.len()==64&&v.bytes().all(|b|b.is_ascii_digit()||matches!(b,b'a'..=b'f'))}
fn uuid(v:&str)->bool{Uuid::parse_str(v).is_ok_and(|u|u.get_version_num()==4&&u.to_string()==v)}
fn request_id(v:u64)->bool{(1..=MAX_SAFE_ID).contains(&v)}
fn digest(v:&impl Message)->String{format!("{:x}",Sha256::digest(v.encode_to_vec()))}
fn review_digest(v:&ReviewNativeOwnerRules)->String{let mut copy=v.clone();copy.review_sha256.clear();digest(&copy)}
fn valid_rules(rules:&[String])->bool{rules.len()<=8&&rules.iter().all(|r|!r.trim().is_empty()&&r.len()<=1024
    &&!r.chars().any(|c|c.is_control()&&!matches!(c,'\r'|'\n'|'\t')))}
pub(crate) fn open_request(req:NativeOwnerRulesOpenEdit)->Wire<lane::OpenEdit>{
    let scope=req.scope.ok_or_else(read::invalid)?;read::scope_level(&scope)?;
    if req.saved_revision>MAX_SAFE_ID||!sha(&req.old_rules_sha256){return Err(read::invalid())}
    Ok(lane::OpenEdit{scope,saved_revision:req.saved_revision,old_rules_sha256:req.old_rules_sha256})
}
pub(crate) fn commit_request(req:&NativeOwnerRulesCommitEdit)->Wire<lane::CommitEdit>{
    let scope=req.scope.clone().ok_or_else(read::invalid)?;read::scope_level(&scope)?;
    if !uuid(&req.edit_view_id)||req.saved_revision>MAX_SAFE_ID||!sha(&req.old_rules_sha256)||!valid_rules(&req.next_rules){return Err(read::invalid())}
    Ok(lane::CommitEdit{scope,edit_view_id:req.edit_view_id.clone(),saved_revision:req.saved_revision,
        old_rules_sha256:req.old_rules_sha256.clone(),next_rules:req.next_rules.clone()})
}
pub(crate) fn view(v:&lane::EditView)->NativeOwnerRulesEditView{
    NativeOwnerRulesEditView{scope:Some(v.scope.clone()),saved_revision:v.saved_revision,old_rules:v.old_rules.clone(),
        edit_view_id:v.edit_view_id.clone(),old_rules_sha256:v.old_rules_sha256.clone()}
}
pub(crate) fn valid_key(k:&NativeReviewCancellationKey)->bool{
    uuid(&k.owner_session)&&k.operation_kind==NativeReviewOperationKind::OwnerRulesEdit as i32
        &&request_id(k.application_request_id)&&request_id(k.reverse_request_id)&&uuid(&k.review_id)
        &&sha(&k.request_sha256)&&sha(&k.review_sha256)&&uuid(&k.edit_view_id)
}
pub(crate) fn key(review:&ReviewNativeOwnerRules)->Result<NativeReviewCancellationKey>{
    let req=review.request.as_ref().ok_or_else(||anyhow::anyhow!("Missing exact Rules request"))?;
    let scope=req.scope.as_ref().ok_or_else(||anyhow::anyhow!("Missing exact Rules scope"))?;
    let k=NativeReviewCancellationKey{owner_session:scope.owner_session.clone(),operation_kind:NativeReviewOperationKind::OwnerRulesEdit as i32,
        application_request_id:review.application_request_id,reverse_request_id:review.reverse_request_id,review_id:review.review_id.clone(),
        request_sha256:review.request_sha256.clone(),review_sha256:review.review_sha256.clone(),edit_view_id:req.edit_view_id.clone()};
    ensure!(valid_key(&k),"Invalid Rules cancellation identity");Ok(k)
}
/// Formal exact wire commitment, distinct from the private lane commitment.
pub(crate) fn build_review(req:NativeOwnerRulesCommitEdit,prepared:&lane::PreparedRulesCommit,app:u64,reverse:u64)->Result<(ReviewNativeOwnerRules,NativeReviewCancellationKey)>{
    let r=commit_request(&req)?;let c=prepared.challenge();
    ensure!(r.scope==c.view.scope&&r.edit_view_id==c.view.edit_view_id&&r.saved_revision==c.view.saved_revision
        &&r.old_rules_sha256==c.view.old_rules_sha256&&r.next_rules==c.next_rules
        &&valid_rules(&c.view.old_rules)&&lane::rules_digest(&c.view.old_rules)==c.view.old_rules_sha256
        &&(r.saved_revision>0||c.view.old_rules.is_empty()),"Exact owner Rules review changed");
    let mut review=ReviewNativeOwnerRules{request_sha256:digest(&req),review_sha256:String::new(),request:Some(req),
        view:Some(view(&c.view)),review_id:c.review_id.clone(),application_request_id:app,reverse_request_id:reverse};
    review.review_sha256=review_digest(&review);
    let key=key(&review)?;Ok((review,key))
}
pub(crate) fn decision(prepared:&lane::PreparedRulesCommit,key:&NativeReviewCancellationKey,response:Option<HostResponse>)->lane::RulesDecision{
    // Never map a wrong, absent, cancelled, or foreign reverse response to
    // positive consent. A false decision only lets the real review retire;
    // it is not evidence of a native UI click.
    let approved=response.is_some_and(|r|r.request_id==key.reverse_request_id&&matches!(r.result,
        Some(host_response::Result::NativeOwnerRulesDecision(v)) if v.approved&&v.key.as_ref()==Some(key)));
    let c=prepared.challenge();
    lane::RulesDecision{scope:c.view.scope.clone(),edit_view_id:c.view.edit_view_id.clone(),review_id:c.review_id.clone(),
        request_sha256:c.request_sha256.clone(),review_sha256:c.review_sha256.clone(),approved}
}
pub(crate) fn result(scope:NativeOwnerRuleScope,key:NativeReviewCancellationKey,result:OwnerRuleEditResult)->NativeOwnerRulesCommitResult{
    use NativeOwnerRulesCommitOutcome as O;
    let (outcome,revision,cancelled,catalog_initialization_attempted)=match result{
        Ok(v)=>(if v.changed{O::Committed}else{O::Unchanged},Some(v.revision),None,None),
        Err(OwnerRuleEditFailure::BeforeCommit{cancelled,catalog_initialization_attempted})=>(O::BeforeCommit,None,Some(cancelled),Some(catalog_initialization_attempted)),
        Err(OwnerRuleEditFailure::CommitUnconfirmed{catalog_initialization_attempted})=>(O::CommitUnconfirmed,None,None,Some(catalog_initialization_attempted)),
        Err(OwnerRuleEditFailure::CommittedBindingUnconfirmed{receipt})=>(O::CommittedBindingUnconfirmed,Some(receipt.revision),None,None),
    };
    NativeOwnerRulesCommitResult{scope:Some(scope),key:Some(key),outcome:outcome as i32,revision,cancelled,catalog_initialization_attempted}
}
