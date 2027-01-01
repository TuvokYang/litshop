//! Private native owner Rules edit gate, reconstructed after workspace loss.
//! No Application/Host method, startup flag, or capability activates it.
//! The future trusted single-reader transport must bind exact original frame
//! identities and native consent and register the review-owned cancel token.
//! A renderer/model may not authorize this port.
use crate::{owner_rules_read as read,NativeOwnerRuleScope,RpcError};
use anyhow::{ensure,Result};
use litshop_plugins::execution_result_guard::ResultGuard;
use litshop_research::{owner_rule_policy::{OwnerRuleEditReview,OwnerRuleEditCancellation,OwnerRuleEditResult},study_runner::NativeOwnerRuleReview};
use prost::Message;
use sha2::{Digest,Sha256};
use std::time::{Duration,Instant};
use uuid::Uuid;

type Wire<T>=std::result::Result<T,RpcError>;
const TTL:Duration=Duration::from_secs(120);
fn id()->String{Uuid::new_v4().to_string()}
fn hash(fields:&[&[u8]])->String{
    let mut h=Sha256::new();
    for f in fields{h.update((f.len() as u64).to_be_bytes());h.update(f);}
    format!("{:x}",h.finalize())
}
#[derive(Clone,PartialEq,Message)]
struct OrderedRules{#[prost(string,repeated,tag="1")] rules:Vec<String>}
/// Exact ordered content witness, independent of map ordering.
pub(crate) fn rules_digest(rules:&[String])->String{
    format!("{:x}",Sha256::digest(OrderedRules{rules:rules.to_vec()}.encode_to_vec()))
}
#[derive(Clone)]
pub(crate) struct OpenEdit{pub scope:NativeOwnerRuleScope,pub saved_revision:u64,pub old_rules_sha256:String}
#[derive(Clone,PartialEq)]
pub(crate) struct EditView{
    pub scope:NativeOwnerRuleScope,pub edit_view_id:String,pub saved_revision:u64,
    pub old_rules_sha256:String,pub old_rules:Vec<String>,
}
#[derive(Clone)]
pub(crate) struct CommitEdit{
    pub scope:NativeOwnerRuleScope,pub edit_view_id:String,pub saved_revision:u64,
    pub old_rules_sha256:String,pub next_rules:Vec<String>,
}
/// Internal immutable challenge. This is not the future wire schema: its
/// adapter must additionally compare canonical generated protobuf request
/// and challenge digests and separate original application/reverse IDs.
#[derive(Clone,PartialEq)]
pub(crate) struct RulesChallenge{
    pub view:EditView,pub next_rules:Vec<String>,pub review_id:String,
    pub request_sha256:String,pub review_sha256:String,
}
#[derive(Clone)]
pub(crate) struct RulesDecision{
    pub scope:NativeOwnerRuleScope,pub edit_view_id:String,pub review_id:String,
    pub request_sha256:String,pub review_sha256:String,pub approved:bool,
}
pub(crate) enum HeldReview{Global(OwnerRuleEditReview),Research(NativeOwnerRuleReview)}
impl HeldReview{
    pub(crate) fn cancellation(&self)->OwnerRuleEditCancellation{
        match self{Self::Global(r)=>r.cancellation(),Self::Research(r)=>r.cancellation()}
    }
    fn expected_revision(&self)->u64{
        match self{Self::Global(r)=>r.expected_revision(),Self::Research(r)=>r.expected_revision()}
    }
    fn current_rules(&self)->&[String]{
        match self{Self::Global(r)=>r.current_rules(),Self::Research(r)=>r.current_rules()}
    }
    fn task_revision(&self)->Option<u64>{
        match self{Self::Global(_)=>None,Self::Research(r)=>r.task_revision()}
    }
    fn proposed_rules(&self)->&[String]{
        match self{Self::Global(r)=>r.proposed_rules(),Self::Research(r)=>r.proposed_rules()}
    }
}
pub(crate) struct HeldEdit{
    view:EditView,deadline:Instant,pub(crate) review:HeldReview,guard:ResultGuard,
}
impl HeldEdit{
    pub(crate) fn scope(&self)->&NativeOwnerRuleScope{&self.view.scope}
    pub(crate) fn guard(&self)->&ResultGuard{&self.guard}
}
pub(crate) struct PreparedRulesCommit{
    challenge:RulesChallenge,review:HeldReview,deadline:Instant,guard:ResultGuard,
}
impl PreparedRulesCommit{
    pub(crate) fn challenge(&self)->&RulesChallenge{&self.challenge}
    pub(crate) fn deadline(&self)->Instant{self.deadline}
    /// The sole input reader may hold only this actual cancel-only handle.
    pub(crate) fn cancellation(&self)->OwnerRuleEditCancellation{self.review.cancellation()}
}
#[derive(Default)]
pub(crate) struct OwnerRulesWriteLane{
    enabled:bool,held:Option<HeldEdit>,prepared:Option<(String,OwnerRuleEditCancellation)>,
}
impl Drop for OwnerRulesWriteLane{
    fn drop(&mut self){self.invalidate();}
}
impl OwnerRulesWriteLane{
    /// Only the trusted selected owner startup may activate this private
    /// lane. No current startup or public wire entry invokes this function.
    pub(crate) fn activate(&mut self,owner_active:bool,startup:bool,review_host:bool,cancellable_input:bool){
        self.invalidate();
        self.enabled=owner_active&&startup&&review_host&&cancellable_input;
    }
    pub(crate) fn enabled(&self)->bool{self.enabled}
    pub(crate) fn invalidate(&mut self){
        if let Some(held)=self.held.take(){held.review.cancellation().cancel();}
        if let Some((_,token))=self.prepared.take(){token.cancel();}
    }
    /// Only the actual wrapper calls with a reviewed current physical root
    /// and exact scope, never a caller-supplied or serialized review.
    pub(crate) fn open(&mut self,req:OpenEdit,review:HeldReview,guard:&ResultGuard)->Wire<EditView>{
        self.invalidate();
        if !self.enabled{return Err(read::unavailable())}
        read::scope_level(&req.scope)?;
        if matches!(&review,HeldReview::Global(_))!=(req.scope.level==crate::NativeOwnerRuleLevel::Global as i32)
            ||review.task_revision()!=req.scope.task_revision
            ||review.expected_revision()!=req.saved_revision
            ||rules_digest(review.current_rules())!=req.old_rules_sha256{return Err(read::stale())}
        read::checked_view(req.scope.clone(),review.expected_revision(),review.current_rules(),guard).map_err(|_|read::stale())?;
        let view=EditView{scope:req.scope,edit_view_id:id(),saved_revision:req.saved_revision,
            old_rules_sha256:req.old_rules_sha256,old_rules:review.current_rules().to_vec()};
        self.held=Some(HeldEdit{view:view.clone(),deadline:Instant::now()+TTL,review,guard:guard.clone()});
        Ok(view)
    }
    /// One-use even on a malformed or stale attempted edit.
    pub(crate) fn take_edit(&mut self,req:&CommitEdit)->Wire<HeldEdit>{
        let held=self.held.take().ok_or_else(read::stale)?;
        if !self.enabled||Instant::now()>=held.deadline||held.view.scope!=req.scope
            ||held.view.edit_view_id!=req.edit_view_id||held.view.saved_revision!=req.saved_revision
            ||held.view.old_rules_sha256!=req.old_rules_sha256{
            held.review.cancellation().cancel();return Err(read::stale())
        }
        Ok(held)
    }
    /// Only after wrapper rechecks original row/root/scope and changes draft
    /// on the same move-only domain review. Original redemption deadline
    /// remains unchanged; no silent renewal during preparation.
    pub(crate) fn prepare(&mut self,held:HeldEdit,req:&CommitEdit)->Wire<PreparedRulesCommit>{
        let build=(||->Result<_>{
            ensure!(self.enabled&&self.prepared.is_none()&&Instant::now()<held.deadline
                &&held.view.scope==req.scope&&held.view.edit_view_id==req.edit_view_id
                &&held.view.saved_revision==req.saved_revision&&held.view.old_rules_sha256==req.old_rules_sha256
                &&held.review.expected_revision()==held.view.saved_revision
                &&held.review.current_rules()==held.view.old_rules.as_slice()&&held.review.task_revision()==req.scope.task_revision
                &&held.review.proposed_rules()==req.next_rules.as_slice(),"Rules review changed");
            read::checked_view(req.scope.clone(),held.view.saved_revision,&held.view.old_rules,&held.guard)?;
            for rule in &req.next_rules{held.guard.check_bytes(rule.as_bytes())?;}
            let scope=req.scope.encode_to_vec();
            let old=OrderedRules{rules:held.view.old_rules.clone()}.encode_to_vec();
            let next=OrderedRules{rules:req.next_rules.clone()}.encode_to_vec();
            let request_sha256=hash(&[b"litshop.owner-rules.request.v1",&scope,req.edit_view_id.as_bytes(),
                &req.saved_revision.to_be_bytes(),req.old_rules_sha256.as_bytes(),&next]);
            let review_id=id();
            let review_sha256=hash(&[b"litshop.owner-rules.review.v1",review_id.as_bytes(),request_sha256.as_bytes(),&scope,&old,&next]);
            Ok(RulesChallenge{view:held.view.clone(),next_rules:req.next_rules.clone(),review_id,request_sha256,review_sha256})
        })().map_err(|_|read::stale())?;
        self.prepared=Some((build.review_id.clone(),held.review.cancellation()));
        Ok(PreparedRulesCommit{challenge:build,review:held.review,deadline:held.deadline,guard:held.guard})
    }
    /// Consumes exact prepared ID irrespective of approval. Expiry is a
    /// redemption deadline, not a timer/rollback promise during SQLite.
    pub(crate) fn redeem(&mut self,prepared:PreparedRulesCommit,decision:&RulesDecision,scope:&NativeOwnerRuleScope)
        ->Wire<(HeldReview,ResultGuard,bool)>{
        let Some((expected,_))=self.prepared.as_ref()else{return Err(read::stale())};
        if expected!=&prepared.challenge.review_id{return Err(read::stale())}
        let (_,token)=self.prepared.take().expect("exact prepared review");
        if !self.enabled||Instant::now()>=prepared.deadline||&prepared.challenge.view.scope!=scope
            ||decision.scope!=*scope||decision.edit_view_id!=prepared.challenge.view.edit_view_id
            ||decision.review_id!=prepared.challenge.review_id
            ||decision.request_sha256!=prepared.challenge.request_sha256
            ||decision.review_sha256!=prepared.challenge.review_sha256{
            token.cancel();return Err(read::stale())
        }
        Ok((prepared.review,prepared.guard,decision.approved))
    }
}
/// Observed COMMIT cannot become a clean denial because an outer physical
/// owner binding changed. Actual domain uncertainty is preserved unmodified.
pub(crate) fn verify_after_commit(result:OwnerRuleEditResult,current:impl FnOnce()->bool)->OwnerRuleEditResult{
    use litshop_research::owner_rule_policy::OwnerRuleEditFailure;
    match result{
        Ok(receipt)=>if current(){Ok(receipt)}else if receipt.changed{
            Err(OwnerRuleEditFailure::CommittedBindingUnconfirmed{receipt})
        }else{
            Err(OwnerRuleEditFailure::BeforeCommit{cancelled:false,catalog_initialization_attempted:false})
        },
        Err(error)=>Err(error),
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    use crate::{agent_settings_owner::AgentSettingsOwner,HostCapabilities,NativeOwnerRuleLevel};
    use litshop_research::owner_rule_policy::{OwnerRuleEditFailure,OwnerRuleEditReceipt};
    fn global(owner:&AgentSettingsOwner)->NativeOwnerRuleScope{
        NativeOwnerRuleScope{owner_session:owner.session().into(),level:NativeOwnerRuleLevel::Global as i32,
            project_id:None,project_generation:None,task_id:None,task_revision:None}
    }
    fn request(scope:NativeOwnerRuleScope,revision:u64,rules:&[String])->OpenEdit{
        OpenEdit{scope,saved_revision:revision,old_rules_sha256:rules_digest(rules)}
    }
    fn edit(view:&EditView,value:&str)->CommitEdit{
        CommitEdit{scope:view.scope.clone(),edit_view_id:view.edit_view_id.clone(),saved_revision:view.saved_revision,
            old_rules_sha256:view.old_rules_sha256.clone(),next_rules:vec![value.into()]}
    }
    fn decision(p:&PreparedRulesCommit,approved:bool)->RulesDecision{
        let c=p.challenge();
        RulesDecision{scope:c.view.scope.clone(),edit_view_id:c.view.edit_view_id.clone(),review_id:c.review_id.clone(),
            request_sha256:c.request_sha256.clone(),review_sha256:c.review_sha256.clone(),approved}
    }
    #[test]
    fn native_global_rules_owner_port_requires_separate_gate_exact_approval_and_real_cancellation()->Result<()>{
        let dir=tempfile::tempdir()?;let root=dir.path().canonicalize()?;
        let registry=root.join("agent-profiles.json");let db=root.join("study-owner-rules.sqlite3");
        let mut owner=AgentSettingsOwner::open(&root,true)?;
        owner.activate(Some(&HostCapabilities{agent_settings_owner:true,agent_role_review:true,native_owner_rules_read:true,..Default::default()}));
        let guard=ResultGuard::default();let scope=global(&owner);
        let open=||request(scope.clone(),0,&[]);
        assert!(owner.open_rules_edit(open(),&guard).is_err());
        owner.enable_rules_writer(true,true,false);assert!(owner.open_rules_edit(open(),&guard).is_err());
        owner.enable_rules_writer(false,true,true);assert!(owner.open_rules_edit(open(),&guard).is_err());
        owner.enable_rules_writer(true,false,true);assert!(owner.open_rules_edit(open(),&guard).is_err());
        owner.enable_rules_writer(true,true,true);
        let mut wrong=open();wrong.scope.owner_session=id();assert!(owner.open_rules_edit(wrong,&guard).is_err());
        let view=owner.open_rules_edit(open(),&guard)?;assert!(!db.exists());
        let mut stale=edit(&view,"Review source");stale.old_rules_sha256="0".repeat(64);
        assert!(owner.prepare_rules_commit(stale).is_err());
        assert!(owner.prepare_rules_commit(edit(&view,"Review source")).is_err(),"failed preparation consumes the view");
        let view=owner.open_rules_edit(open(),&guard)?;let prep=owner.prepare_rules_commit(edit(&view,"Review source"))?;
        assert!(!db.exists());let mut forged=decision(&prep,true);forged.review_sha256="0".repeat(64);
        assert!(owner.apply_rules_commit(prep,&forged).is_err());assert!(!db.exists());
        let view=owner.open_rules_edit(open(),&guard)?;let prep=owner.prepare_rules_commit(edit(&view,"Review source"))?;
        let no=decision(&prep,false);
        assert_eq!(owner.apply_rules_commit(prep,&no)?,Err(OwnerRuleEditFailure::BeforeCommit{cancelled:false,catalog_initialization_attempted:false}));
        assert!(!db.exists());
        let view=owner.open_rules_edit(open(),&guard)?;let prep=owner.prepare_rules_commit(edit(&view,"Review source"))?;
        let cancelled=prep.cancellation();assert!(cancelled.cancel());let yes=decision(&prep,true);
        assert_eq!(owner.apply_rules_commit(prep,&yes)?,Err(OwnerRuleEditFailure::BeforeCommit{cancelled:true,catalog_initialization_attempted:false}));
        assert!(!cancelled.cancel());assert!(!db.exists());
        let view=owner.open_rules_edit(open(),&guard)?;let prep=owner.prepare_rules_commit(edit(&view,"Review source"))?;
        let yes=decision(&prep,true);let handle=prep.cancellation();
        assert_eq!(owner.apply_rules_commit(prep,&yes)??,OwnerRuleEditReceipt{revision:1,changed:true});assert!(!handle.cancel());
        let current=OwnerRuleEditReview::prepare_global(&registry,vec![],&guard)?;
        assert_eq!(current.expected_revision(),1);assert_eq!(current.current_rules(),&["Review source".to_owned()]);
        assert!(owner.open_rules_edit(open(),&guard).is_err());
        let current_req=request(scope.clone(),1,current.current_rules());drop(current);
        let view=owner.open_rules_edit(current_req.clone(),&guard)?;
        let old=owner.prepare_rules_commit(edit(&view,"Stale draft"))?;
        let old_decision=decision(&old,true);let old_cancel=old.cancellation();
        let next=owner.open_rules_edit(current_req.clone(),&guard)?;
        assert!(old_cancel.cancel());assert!(owner.apply_rules_commit(old,&old_decision).is_err());
        let prep=owner.prepare_rules_commit(edit(&next,"Review source"))?;let yes=decision(&prep,true);
        assert_eq!(owner.apply_rules_commit(prep,&yes)??,OwnerRuleEditReceipt{revision:1,changed:false});
        // Concurrent real owner row changes cannot silently refresh review.
        let view=owner.open_rules_edit(current_req,&guard)?;
        OwnerRuleEditReview::prepare_global(&registry,vec!["New owner rule".into()],&guard)?.approve_global_guarded(true,&guard)?;
        assert!(owner.prepare_rules_commit(edit(&view,"Must not overwrite")).is_err());
        let reread=OwnerRuleEditReview::prepare_global(&registry,vec![],&guard)?;
        assert_eq!(reread.expected_revision(),2);assert_eq!(reread.current_rules(),&["New owner rule".to_owned()]);
        Ok(())
    }
    #[test]
    fn native_rules_edit_and_prepared_review_expire_without_renewing_or_creating_catalog()->Result<()>{
        let dir=tempfile::tempdir()?;let root=dir.path().canonicalize()?;
        let registry=root.join("agent-profiles.json");let db=root.join("study-owner-rules.sqlite3");
        let guard=ResultGuard::default();
        let scope=NativeOwnerRuleScope{owner_session:id(),level:NativeOwnerRuleLevel::Global as i32,
            project_id:None,project_generation:None,task_id:None,task_revision:None};
        let mut lane=OwnerRulesWriteLane::default();lane.activate(true,true,true,true);
        let open=|lane:&mut OwnerRulesWriteLane|->Result<EditView>{
            let review=OwnerRuleEditReview::prepare_global(&registry,vec![],&guard)?;
            Ok(lane.open(request(scope.clone(),0,&[]),HeldReview::Global(review),&guard)?)
        };
        let view=open(&mut lane)?;let req=edit(&view,"Expired edit");
        lane.held.as_mut().unwrap().deadline=Instant::now();
        assert!(lane.take_edit(&req).is_err());assert!(lane.take_edit(&req).is_err());assert!(!db.exists());
        let view=open(&mut lane)?;let req=edit(&view,"Expired while preparing");
        let mut held=lane.take_edit(&req)?;
        let HeldReview::Global(review)=&mut held.review else{panic!("Wrong held owner")};
        review.set_proposed_rules(req.next_rules.clone(),&guard)?;
        held.deadline=Instant::now();assert!(lane.prepare(held,&req).is_err());assert!(!db.exists());
        let view=open(&mut lane)?;let req=edit(&view,"Expired approval");
        let mut held=lane.take_edit(&req)?;
        let HeldReview::Global(review)=&mut held.review else{panic!("Wrong held owner")};
        review.set_proposed_rules(req.next_rules.clone(),&guard)?;
        let original_deadline=held.deadline;
        let mut prepared=lane.prepare(held,&req)?;
        assert_eq!(prepared.deadline,original_deadline,"preparation must not renew the edit window");
        let yes=decision(&prepared,true);
        prepared.deadline=Instant::now();assert!(lane.redeem(prepared,&yes,&scope).is_err());
        assert!(lane.prepared.is_none(),"expired exact approval consumes the review");assert!(!db.exists());
        Ok(())
    }
    #[test]
    fn observed_commit_and_unknown_outcome_never_become_clean_failure(){
        let receipt=OwnerRuleEditReceipt{revision:3,changed:true};
        assert_eq!(verify_after_commit(Ok(receipt),||false),Err(OwnerRuleEditFailure::CommittedBindingUnconfirmed{receipt}));
        assert_eq!(verify_after_commit(Ok(receipt),||true),Ok(receipt));
        let unknown=OwnerRuleEditFailure::CommitUnconfirmed{catalog_initialization_attempted:true};
        assert_eq!(verify_after_commit(Err(unknown),||true),Err(unknown));
        assert_eq!(verify_after_commit(Ok(OwnerRuleEditReceipt{revision:3,changed:false}),||false),
            Err(OwnerRuleEditFailure::BeforeCommit{cancelled:false,catalog_initialization_attempted:false}));
    }
}
