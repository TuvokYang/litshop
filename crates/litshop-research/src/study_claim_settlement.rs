//! Terminalize unresolved exact claim approvals without replay or invented
//! scientific assessment. Existing quiescent historical records require a
//! separate owner review; result inspection itself is always non-mutating.
use super::*;
use crate::{claim_assessment::{ClaimAssessmentRecord,ClaimAssessmentState,ClaimUnavailable},study_project::{StudyProject,StudySnapshot as ProjectSnapshot}};
use litshop_core::literature_validation::ResearchValidationActor;

/// Small fixed conservative serialized Unavailable event budget, reserved for
/// each open row so new work cannot consume its own future terminal receipt.
pub(super) const CLAIM_RETIRE_EVENT_BYTES:u64=512;

#[derive(Clone,Debug,Eq,PartialEq)]
pub struct ClaimSettlementItem {
    pub claim_id:String,
    pub updated_sequence:u64,
    pub actor:ResearchValidationActor,
    pub reason:ClaimUnavailable,
}
fn item(r:&ClaimAssessmentRecord,owner_cancelled:bool)->Result<Option<ClaimSettlementItem>>{
    let reason=match &r.state{
        ClaimAssessmentState::Pending=>if owner_cancelled{ClaimUnavailable::OwnerCancelled}else{ClaimUnavailable::SourceUnavailable},
        ClaimAssessmentState::Admitted{actor,..}=>{
            ensure!(actor==&r.request.approval_actor&&r.admitted_actor.as_ref()==Some(actor),"Claim admission actor differs");
            ClaimUnavailable::DispatchUncertain
        },
        _=>return Ok(None)
    };
    Ok(Some(ClaimSettlementItem{claim_id:r.request.id.clone(),updated_sequence:r.updated_seq,actor:r.request.approval_actor.clone(),reason}))
}
impl Projection{
    pub(super) fn open_claim_count(&self)->u64{
        self.claims.values().filter(|r|matches!(r.state,ClaimAssessmentState::Pending|ClaimAssessmentState::Admitted{..})).count() as u64
    }
    fn claim_settlement_items(&self,include:impl Fn(&ClaimAssessmentRecord)->bool,owner_cancelled:bool)->Result<Vec<ClaimSettlementItem>>{
        let mut rows=self.claims.values().filter(|r|include(r)).map(|r|item(r,owner_cancelled)).collect::<Result<Vec<_>>>()?.into_iter().flatten().collect::<Vec<_>>();
        rows.sort_by_key(|r|r.updated_sequence);
        Ok(rows)
    }
    fn quiescent_claim_items(&self,project:&str,generation:u64)->Result<Vec<ClaimSettlementItem>>{
        ensure!(!self.tasks.values().any(|t|t.task.active_run.is_some()||t.task.status.is_active()),"Reap research attempts before historical claim review");
        let rows=self.claim_settlement_items(|_|true,false)?;
        if rows.is_empty(){return Ok(rows)}
        let main=self.coordinator.main.as_ref().context("Missing resident claim provenance")?;
        let resident=main.resident_verifier.as_ref().context("Missing recorded resident claim service")?;
        ensure!(main.project_id==project&&!main.phase.is_open(),"Close the Coordinator before historical claim repair");
        for row in &rows{
            let a=&row.actor;let t=self.task(&a.task_id)?;
            // The immutable Queue transition was already revalidated against
            // the actual resident assignment + exact Running task/actor on
            // journal replay. No new authorization is inferred here.
            ensure!(a.project_id==project&&a.project_generation<=generation&&a.task_id==resident.task_id
                &&self.runs.contains(&a.attempt_id)&&t.task.active_run.is_none(),
                "Historical claim no longer has an exact retired research attempt");
        }
        Ok(rows)
    }
}
impl StudyStore{
    fn settle_exact_items(&mut self,rows:&[ClaimSettlementItem],guard:&dyn Fn()->bool)->Result<usize>{
        self.healthy()?;
        ensure!(guard(),"Claim retirement revoked");
        let mut actions=Vec::with_capacity(rows.len());
        for row in rows{
            let current=self.state.claims.get(&row.claim_id).context("Claim retirement target changed")?;
            let expected=item(current,row.reason==ClaimUnavailable::OwnerCancelled)?;
            ensure!(expected.as_ref()==Some(row),"Claim retirement receipt changed");
            let action=Action::ClaimAssessment{operation:claim_journal::ClaimEvent::Unavailable{id:row.claim_id.clone(),reason:row.reason}};
            ensure!(serde_json::to_vec(&action)?.len() as u64<=CLAIM_RETIRE_EVENT_BYTES,"Claim terminal event exceeds reserved budget");
            actions.push(action);
        }
        self.append_guarded(actions,guard)?;Ok(rows.len())
    }
    /// Actual driver shutdown has already revoked its disclosure capability.
    /// Retire every open row of this precise actor, not only its current lane.
    pub(crate) fn settle_stopped_claim_actor(&mut self,actor:&ResearchValidationActor,owner_cancelled:bool)->Result<usize>{
        self.healthy()?;
        let rows=self.state.claim_settlement_items(|r|r.request.approval_actor==*actor,owner_cancelled)?;
        self.settle_exact_items(&rows,&||true)
    }
    /// Worker join fallback. Existing per-attempt run UUID is globally unique;
    /// any inconsistent actor in an open row blocks rather than retiring work
    /// from a different epoch. Never fabricates an assessment/dispatch receipt.
    pub(crate) fn settle_reaped_claim_attempt(&mut self,project:&str,generation:u64,task:&str,run:&str,coordinator_epoch:&str,owner_cancelled:bool)->Result<usize>{
        self.healthy()?;
        self.state.attempt(task,run)?;
        let rows=self.state.claim_settlement_items(|r|r.request.approval_actor.attempt_id==run,owner_cancelled)?;
        if let Some(first)=rows.first(){
            ensure!(rows.iter().all(|r|r.actor==first.actor&&r.actor.project_id==project&&r.actor.project_generation==generation
                &&r.actor.task_id==task&&r.actor.coordinator_epoch==coordinator_epoch),"Claim retirement attempt differs");
        }
        self.settle_exact_items(&rows,&||true)
    }
}
/// Move-only host review of not-yet-settled historical rows. An owner UI may
/// show exact actor/attempt and disposition, without exposing raw claim text
/// or credentials. The preview acquires only an idle writer lease, never
/// recovers an abandoned running attempt, and performs no edits.
pub struct QuiescentClaimSettlementReview {
    project:StudyProject,snapshot:ProjectSnapshot,binding:StudyScheduleBinding,
    head_revision:u64,head_sha256:String,rows:Vec<ClaimSettlementItem>,
}
impl QuiescentClaimSettlementReview {
    pub fn prepare(project:&StudyProject,guard:&dyn Fn()->bool)->Result<Self>{
        ensure!(guard(),"Claim settlement review closed");
        let binding=StudyScheduleBinding::open(&project.root().join("schedule"))?;
        let store=binding.open_idle_for_review()?;
        Self::prepare_bound(project,binding,&store,guard)
    }
    fn check_binding(binding:&StudyScheduleBinding,store:&StudyStore,project:&StudyProject)->Result<()>{
        binding.current()?;store.healthy()?;
        ensure!(binding.root==project.root().join("schedule")&&store.root()==binding.root.as_path()
            &&store.db_id==binding.db_id&&store.lock_id==binding.lock_id,"Historical claim scheduler identity changed");
        Ok(())
    }
    fn prepare_bound(project:&StudyProject,binding:StudyScheduleBinding,store:&StudyStore,guard:&dyn Fn()->bool)->Result<Self>{
        ensure!(guard(),"Claim settlement review closed");
        Self::check_binding(&binding,store,project)?;
        let snapshot=project.try_snapshot()?;
        let rows=store.state.quiescent_claim_items(&snapshot.id,snapshot.generation)?;
        ensure!(!rows.is_empty()&&guard()&&project.try_snapshot()?==snapshot,"No current quiescent unresolved claim");
        Ok(Self{project:project.clone(),snapshot,binding,head_revision:store.head.seq,head_sha256:store.head.digest.clone(),rows})
    }
    /// Sole-writer native board already owns the exact scheduler. These paths
    /// neither open a second connection/lease nor recover any abandoned run.
    pub(crate) fn available_held(project:&StudyProject,store:&StudyStore)->Result<bool>{
        ensure!(store.root()==project.root().join("schedule"),"Historical claim repair outside selected research");
        store.healthy()?;
        if store.state.open_claim_count()==0{return Ok(false)}
        let snapshot=project.try_snapshot()?;
        let rows=store.state.quiescent_claim_items(&snapshot.id,snapshot.generation)?;
        Ok(!rows.is_empty()&&project.try_snapshot()?==snapshot)
    }
    pub(crate) fn prepare_held(project:&StudyProject,store:&StudyStore,guard:&dyn Fn()->bool)->Result<Self>{
        let binding=StudyScheduleBinding::open(&project.root().join("schedule"))?;
        Self::prepare_bound(project,binding,store,guard)
    }
    pub fn items(&self)->&[ClaimSettlementItem]{&self.rows}
    pub fn schedule_revision(&self)->u64{self.head_revision}
    /// Owner approval consumes precisely the reviewed rows and reopens their
    /// original database identity. A reopen/renewal/changed status rejects,
    /// even if the same logical task ID survives. No provider call occurs.
    pub fn approve(self,project:&StudyProject,approved:bool,guard:&dyn Fn()->bool)->Result<usize>{
        ensure!(approved&&guard()&&project.root()==self.project.root()&&project.bound_library()==self.project.bound_library(),"Explicit exact historical claim retirement required");
        let mut store=self.binding.open_idle_for_review()?;
        self.approve_held(project,&mut store,approved,guard)
    }
    /// The caller must also ensure the runner owns no retained physical
    /// worker. Guard is cancellation-only and must not reacquire the reviewed
    /// project lock during this transaction.
    pub(crate) fn approve_held(self,project:&StudyProject,store:&mut StudyStore,approved:bool,guard:&dyn Fn()->bool)->Result<usize>{
        ensure!(approved&&guard()&&project.root()==self.project.root()&&project.bound_library()==self.project.bound_library(),"Explicit exact historical claim retirement required");
        Self::check_binding(&self.binding,store,project)?;
        ensure!(store.head.seq==self.head_revision&&store.head.digest==self.head_sha256
            &&store.state.quiescent_claim_items(&self.snapshot.id,self.snapshot.generation)?==self.rows,
            "Historical claim settlement preview changed");
        self.project.try_with_reviewed_snapshot(&self.snapshot,||store.settle_exact_items(&self.rows,guard))
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    use crate::claim_assessment::{ClaimRequest,ClaimSource,sha};
    use crate::study_project::StudyAgentRole;
    use litshop_core::{AgentSourceLocator,AgentSourceSelection,literature_validation::ValidationKey};
    fn role(project:&str,generation:u64,role:StudyAgentRole)->AttemptRoleReceipt{
        AttemptRoleReceipt{project_id:project.into(),project_generation:generation,binding_id:new_id(),binding_revision:1,role,name:format!("{role:?}")}
    }
    fn agent(profile:&str,role:AttemptRoleReceipt)->AttemptAgentReceipt{
        AttemptAgentReceipt{prompt_graph:None,profile_id:profile.into(),profile_revision:1,profile_name:profile.into(),executable_sha256:"a".repeat(64),prompt_sha256:"b".repeat(64),role:Some(role)}
    }
    fn start_legacy(s:&mut StudyStore,project:&str,generation:u64)->Result<ResearchValidationActor>{
        use coordinator::CoordinatorEvent;
        let main=agent("coordinator",role(project,generation,StudyAgentRole::Coordinator));let chat=new_id();
        s.append(vec![Action::Coordinator{operation:CoordinatorEvent::Reserve{project:project.into(),conversation:chat.clone(),expected:None,agent:main.clone(),auxiliary_fingerprint:None}}])?;
        let actor=CoordinatorActor{project_id:project.into(),project_generation:generation,conversation_id:chat,session_epoch:new_id(),agent:main};
        let revision=s.coordinator_progress()?.unwrap().revision;
        s.append(vec![Action::Coordinator{operation:CoordinatorEvent::Activate{expected:revision,actor:actor.clone()}}])?;
        let id=new_id();let verifier=role(project,generation,StudyAgentRole::Verifier);let revision=s.coordinator_progress()?.unwrap().revision;
        s.append(vec![Action::Coordinator{operation:CoordinatorEvent::Delegate{expected:revision,source:CoordinatorControl{actor:actor.clone(),turn:1,request_id:new_id(),native:None,xml:None},id:id.clone(),
            spec:TaskSpec{title:"Resident verifier".into(),prompt:"Controlled fixture".into(),dependencies:vec![],parent_id:None,prompt_config:None},
            agent:TaskAgentChoice{profile_id:"verifier".into(),profile_revision:1,binding:Some((verifier.binding_id.clone(),verifier.binding_revision))},target_role:verifier.clone(),intent:DelegationIntent::OneShot}}])?;
        let task_revision=s.state.task(&id)?.task.revision;let revision=s.coordinator_progress()?.unwrap().revision;
        crate::study_scheduler::tests::append_legacy_fixture(s,&[
            Action::Coordinator{operation:CoordinatorEvent::ResidentVerifier{expected:revision,previous:None,actor:actor.clone(),task:id.clone(),task_revision,target_role:verifier.clone(),association_revision:Some("c".repeat(64)),owner_renewal:false}}]);
        let run=new_id();
        crate::study_scheduler::tests::append_legacy_fixture(s,&[
            Action::Claim{id:id.clone(),expected:task_revision,run:run.clone(),dependencies:vec![],resident_binding:None},
            Action::Running{id:id.clone(),run:run.clone(),agent:Some(agent("verifier",verifier)),descriptor_reviewed:false}]);
        Ok(ResearchValidationActor{project_id:project.into(),project_generation:generation,task_id:id,attempt_id:run,session_epoch:new_id(),coordinator_epoch:actor.session_epoch})
    }
    fn queue(s:&mut StudyStore,actor:&ResearchValidationActor,text:&str)->Result<String>{
        let unit=new_id();let claim=text.to_owned();let id=new_id();
        s.queue_claim(ClaimRequest{id:id.clone(),project_id:actor.project_id.clone(),project_generation:actor.project_generation,reference_id:new_id(),
            source_key:ValidationKey{unit_id:unit.clone(),revision:1,manifest_sha256:"d".repeat(64)},
            source:ClaimSource::Plaintext{selection:AgentSourceSelection{unit_id:unit,revision:1,locator:AgentSourceLocator::AttachmentUtf8{attachment_id:new_id(),version:1,sha256:"e".repeat(64)},offset:0,length:8}},
            approval_actor:actor.clone(),claim_sha256:sha(claim.as_bytes()),claim,quote_sha256:"f".repeat(64),supersedes:None},&||true)?;
        Ok(id)
    }
    #[test]
    fn exact_actor_settlement_all_open_rows_no_success_and_no_foreign_epoch()->Result<()>{
        let d=tempfile::tempdir()?;let project=new_id();let mut s=StudyStore::create(d.path(),"Claim settlement","")?;
        let actor=start_legacy(&mut s,&project,1)?;
        let pending1=queue(&mut s,&actor,"Pending A")?;let pending2=queue(&mut s,&actor,"Pending B")?;let admitted=queue(&mut s,&actor,"Admitted")?;
        s.admit_claim(&admitted,actor.clone(),"f".repeat(64),&||true)?;
        let mut foreign=actor.clone();foreign.session_epoch=new_id();
        assert_eq!(s.settle_stopped_claim_actor(&foreign,true)?,0);assert_eq!(s.state.open_claim_count(),3);
        assert_eq!(s.settle_stopped_claim_actor(&actor,true)?,3);assert_eq!(s.settle_stopped_claim_actor(&actor,true)?,0);
        for id in [pending1,pending2]{assert!(matches!(s.state.claims[&id].state,ClaimAssessmentState::Unassessed{reason:ClaimUnavailable::OwnerCancelled}));assert!(s.state.claims[&id].admitted_actor.is_none());}
        assert!(matches!(s.state.claims[&admitted].state,ClaimAssessmentState::Unassessed{reason:ClaimUnavailable::DispatchUncertain}));
        assert_eq!(s.state.claims[&admitted].admitted_actor.as_ref(),Some(&actor));
        s.finish(&actor.task_id,&actor.attempt_id,TaskStatus::Cancelled,"Test stopped")?;
        let revision=s.coordinator_progress()?.unwrap().revision;s.append(vec![Action::Coordinator{operation:coordinator::CoordinatorEvent::Close{expected:revision}}])?;
        drop(s);let s=StudyStore::open(d.path())?;assert_eq!(s.state.open_claim_count(),0);Ok(())
    }
    #[cfg(target_os="linux")]
    #[test]
    #[ignore="actual retained StudyRunner writer, requires verified local workspace filesystem"]
    fn historical_native_claim_settlement_uses_sole_runner_writer_and_rechecks_review()->Result<()>{
        use crate::study_runner::StudyRunner;
        let base=std::env::var_os("LITSHOP_TEST_ARCHIVE_EXT_ROOT").context("Verified test-only filesystem required")?;
        let d=tempfile::tempdir_in(base)?;let lib=litshop_core::Library::open(d.path().join("library"))?;
        let project=StudyProject::create(&d.path().join("studies"),lib.root(),"Legacy claims","")?;
        let p=project.snapshot()?;let schedule=project.root().join("schedule");fs::create_dir(&schedule)?;
        let mut s=StudyStore::create(&schedule,"Claims","")?;
        let actor=start_legacy(&mut s,&p.id,p.generation)?;
        let pending=queue(&mut s,&actor,"Queued orphan")?;let admitted=queue(&mut s,&actor,"Admitted orphan")?;
        s.admit_claim(&admitted,actor.clone(),"f".repeat(64),&||true)?;
        s.finish(&actor.task_id,&actor.attempt_id,TaskStatus::Cancelled,"Historical stop")?;
        let revision=s.coordinator_progress()?.unwrap().revision;s.append(vec![Action::Coordinator{operation:coordinator::CoordinatorEvent::Close{expected:revision}}])?;
        let mut runner=StudyRunner::new(s,1)?;
        assert_eq!(runner.active_count(),0);assert!(runner.native_historical_claim_settlement_available(&project)?);
        assert!(QuiescentClaimSettlementReview::prepare(&project,&||true).is_err(),"Second writer must remain unavailable while board owns scheduler");
        let review=runner.prepare_native_historical_claim_settlement(&project,&||true)?;
        assert_eq!(review.task_title(),"Resident verifier");assert_eq!(review.items().len(),2);
        assert!(runner.approve_native_historical_claim_settlement(&project,review,false,&||true).is_err());
        let stale=runner.prepare_native_historical_claim_settlement(&project,&||true)?;
        runner.store_mut()?.add_task(TaskSpec{title:"Changed head".into(),prompt:"No claim mutation".into(),parent_id:None,dependencies:vec![],prompt_config:None})?;
        assert!(runner.approve_native_historical_claim_settlement(&project,stale,true,&||true).is_err());
        let review=runner.prepare_native_historical_claim_settlement(&project,&||true)?;
        assert!(runner.approve_native_historical_claim_settlement(&project,review,true,&||false).is_err());
        let current=runner.prepare_native_historical_claim_settlement(&project,&||true)?;
        assert_eq!(runner.approve_native_historical_claim_settlement(&project,current,true,&||true)?,2);
        assert!(!runner.native_historical_claim_settlement_available(&project)?);
        let rows=runner.native_claim_history(&project,0,16)?;
        assert!(rows.iter().any(|r|r.request.id==pending&&matches!(r.state,ClaimAssessmentState::Unassessed{reason:ClaimUnavailable::SourceUnavailable})));
        assert!(rows.iter().any(|r|r.request.id==admitted&&r.admitted_actor.as_ref()==Some(&actor)&&matches!(r.state,ClaimAssessmentState::Unassessed{reason:ClaimUnavailable::DispatchUncertain})));
        runner.shutdown_blocking()?;
        let s=StudyStore::open(&schedule)?;assert_eq!(s.state.open_claim_count(),0);
        Ok(())
    }
    #[cfg(target_os="linux")]
    #[test]
    #[ignore="real SQLite and owner-reviewed quiescent repair, requires verified local workspace filesystem"]
    fn historical_owner_claim_settlement_denied_stale_and_exact_reopen()->Result<()>{
        let base=std::env::var_os("LITSHOP_TEST_ARCHIVE_EXT_ROOT").context("Verified test-only filesystem required")?;
        let d=tempfile::tempdir_in(base)?;let lib=litshop_core::Library::open(d.path().join("library"))?;
        let project=StudyProject::create(&d.path().join("studies"),lib.root(),"Legacy claims","")?;
        let p=project.snapshot()?;let schedule=project.root().join("schedule");fs::create_dir(&schedule)?;
        let mut s=StudyStore::create(&schedule,"Claims","")?;
        let actor=start_legacy(&mut s,&p.id,p.generation)?;
        let pending=queue(&mut s,&actor,"Pending orphan")?;let admitted=queue(&mut s,&actor,"Admitted orphan")?;
        s.admit_claim(&admitted,actor.clone(),"f".repeat(64),&||true)?;
        s.finish(&actor.task_id,&actor.attempt_id,TaskStatus::Cancelled,"Historical stop")?;
        let revision=s.coordinator_progress()?.unwrap().revision;s.append(vec![Action::Coordinator{operation:coordinator::CoordinatorEvent::Close{expected:revision}}])?;
        drop(s);
        let review=QuiescentClaimSettlementReview::prepare(&project,&||true)?;
        assert_eq!(review.items().len(),2);assert!(review.approve(&project,false,&||true).is_err());
        let stale=QuiescentClaimSettlementReview::prepare(&project,&||true)?;
        let mut s=StudyStore::open(&schedule)?;
        s.add_task(TaskSpec{title:"Changed head".into(),prompt:"No claim mutation".into(),parent_id:None,dependencies:vec![],prompt_config:None})?;
        drop(s);assert!(stale.approve(&project,true,&||true).is_err());
        let review=QuiescentClaimSettlementReview::prepare(&project,&||true)?;
        assert_eq!(review.approve(&project,true,&||true)?,2);
        let s=StudyStore::open(&schedule)?;
        assert!(matches!(s.state.claims[&pending].state,ClaimAssessmentState::Unassessed{reason:ClaimUnavailable::SourceUnavailable}));
        assert!(matches!(s.state.claims[&admitted].state,ClaimAssessmentState::Unassessed{reason:ClaimUnavailable::DispatchUncertain}));
        assert_eq!(s.state.claims[&admitted].admitted_actor.as_ref(),Some(&actor));
        assert_eq!(s.state.open_claim_count(),0);drop(s);
        assert!(QuiescentClaimSettlementReview::prepare(&project,&||true).is_err());Ok(())
    }
}
