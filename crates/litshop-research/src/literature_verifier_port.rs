//! Coordinator-managed bibliographic work queue. This is a host-only port for
//! a *resident* Verifier actor, not a second scheduler nor a provider launcher.
//! User/Coordinator may delegate one reviewed verifier and later feed bounded
//! batches into that exact live session. Official receipts require a trusted
//! source connector independently authorized by the host.
use super::*;
use crate::study_project::{StudyProject,StudySnapshot,StudyAgentRole};
use crate::resident_associations::ResidentAssociationLease;
use crate::study_scheduler::{StudyStore,TaskStatus,CoordinatorPhase,AttemptAgentReceipt};
use litshop_core::literature_validation::{ResearchValidationActor,ValidationKey,ResearchValidationItem,ReviewedResearchBatchVerifier,CitationQuery,OfficialCitationEvidence,ResearchValidationClaim,claim_research_validation,drain_research_validation,research_validation_status};
use litshop_plugins::acp_sessions::{SessionManager,SessionPhase,SessionStatus};

const MAX_KEYS:usize=256;
/// Require the trusted host adapter to actually use this one already-open
/// session for exactly one completed provider turn. SessionManager itself
/// serializes prompt submissions. This verifies observed turn receipts, not
/// a model statement; a caller that silently performs no turn cannot publish
/// official results through this research port.
struct OneActorBatch<'a>{sessions:&'a SessionManager,inner:&'a mut dyn ReviewedResearchBatchVerifier}
impl ReviewedResearchBatchVerifier for OneActorBatch<'_>{
    fn verify_batch(&mut self,actor:&ResearchValidationActor,queries:&[CitationQuery],current:&dyn Fn()->bool)->Result<Vec<OfficialCitationEvidence>>{
        let observe=||self.sessions.project_task_status(&actor.project_id,actor.project_generation,&actor.task_id,&actor.attempt_id);
        let before=observe().context("Verifier session unavailable")?;
        ensure!(before.phase==SessionPhase::Ready&&before.active_turn.is_none()&&before.session_epoch==actor.session_epoch&&current(),"Verifier not idle");
        let count=before.started_turn_count.context("Verifier turn counter unavailable")?;
        let evidence=self.inner.verify_batch(actor,queries,current)?;
        let after=observe().context("Verifier session ended")?;
        ensure!(current()&&after.phase==SessionPhase::Ready&&after.active_turn.is_none()&&after.session_epoch==actor.session_epoch
            &&after.started_turn_count==count.checked_add(1)&&after.completed_turn.is_some()&&after.completed_turn!=before.completed_turn,
            "Expected exactly one completed turn on the resident verifier");
        Ok(evidence)
    }
}
/// Inert reviewed request pins one exact project generation, its real main
/// Coordinator epoch, a durable delegated verifier attempt and selected
/// attached literature revisions. No external network permission is implied.
pub struct CoordinatorLiteratureVerifier {
    project:StudyProject,snapshot:StudySnapshot,actor:ResearchValidationActor,
    task_agent:AttemptAgentReceipt,coordinator_agent:AttemptAgentReceipt,
    coordinator_conversation:String,keys:Vec<ValidationKey>,association:ResidentAssociationLease,
}
fn matches_agent(status:&SessionStatus,receipt:&AttemptAgentReceipt,epoch:&str)->bool{
    status.session_epoch==epoch&&status.remote_id.is_some()
        &&matches!(status.phase,SessionPhase::Ready|SessionPhase::Running)
        &&status.binding.profile_id==receipt.profile_id&&status.binding.profile_revision==receipt.profile_revision
        &&status.binding.executable_sha256==receipt.executable_sha256&&status.binding.cwd_fingerprint.is_none()
}
impl CoordinatorLiteratureVerifier {
    /// Host review must show the exact related literature selection, current
    /// delegated Verifier and its route/disclosure. `approved` is owner action,
    /// not a model argument. New references or revisions require a new review.
    /// Repeated review of the same task can extend the scope; the prior
    /// attempt does not transfer a permission or create another actor.
    pub fn prepare(project:&StudyProject,expected:&StudySnapshot,store:&StudyStore,
        coordinator_sessions:&SessionManager,verifier_sessions:&SessionManager,task_id:&str,reference_ids:&[String],approved:bool)->Result<Self>{
        ensure!(approved&&project.snapshot()?==*expected&&store.root()==project.root().join("schedule")&&reference_ids.len()<=MAX_KEYS,"Research verifier scope not reviewed");
        let main=store.coordinator_progress()?.context("No main Coordinator")?;
        let coord=main.actor.as_ref().context("No active Coordinator actor")?;
        ensure!(main.phase==CoordinatorPhase::RecordedActive&&coord.project_id==expected.id&&coord.project_generation==expected.generation,"Coordinator no longer active for project");
        let delegation=main.resident_verifier.as_ref().context("Resident verifier assignment missing")?;
        ensure!(delegation.task_id==task_id&&delegation.coordinator==*coord&&delegation.target_role.role==StudyAgentRole::Verifier,"Not assigned by this Coordinator as resident Verifier");
        let dash=store.dashboard()?;let task=dash.schedule.tasks.iter().find(|t|t.id==task_id).context("Unknown verifier task")?;
        let timeline=dash.timelines.get(task_id).context("Missing verifier attempt history")?;
        let attempt=task.active_run.as_ref().context("Verifier task has no running attempt")?;
        let agent=timeline.last_agent.clone().context("Verifier has no reviewed launch receipt")?;
        ensure!(task.status==TaskStatus::Running&&timeline.last_run.as_ref()==Some(attempt)&&timeline.ended_ms.is_none()
            &&task.assigned_agent.as_ref().is_some_and(|a|a.matches(&agent))&&agent.role.as_ref()==Some(&delegation.target_role),"Stale or non-Verifier attempt");
        let status=verifier_sessions.project_task_status(&expected.id,expected.generation,task_id,attempt).context("No exact verifier session")?;
        let coord_status=coordinator_sessions.project_main_status(&coord.conversation_id,&expected.id,expected.generation).context("No exact Coordinator session")?;
        ensure!(status.phase==SessionPhase::Ready&&matches_agent(&status,&agent,&status.session_epoch)&&matches_agent(&coord_status,&coord.agent,&coord.session_epoch),"Reviewed resident verifier is unavailable or busy");
        let actor=ResearchValidationActor{project_id:expected.id.clone(),project_generation:expected.generation,task_id:task_id.into(),attempt_id:attempt.clone(),session_epoch:status.session_epoch,coordinator_epoch:coord.session_epoch.clone()};
        let association=ResidentAssociationLease::prepare(project,expected,reference_ids,approved)?;
        ensure!(delegation.association_revision.as_ref().is_none_or(|r|r==&association.revision().association_revision),"Approved renewal association scope differs");
        association.enqueue_pending()?;
        let keys=association.approved_keys();let port=Self{project:project.clone(),snapshot:expected.clone(),actor,task_agent:agent,coordinator_agent:coord.agent.clone(),coordinator_conversation:coord.conversation_id.clone(),keys,association};
        ensure!(port.current(store,coordinator_sessions,verifier_sessions),"Verifier scope changed during review");Ok(port)
    }
    pub fn actor(&self)->&ResearchValidationActor{&self.actor}
    /// Pin the exact live Coordinator independently of the scheduler writer.
    /// Called before enqueue on the owning scheduler; callback checks only
    /// the pinned session and current project role metadata, not StudyStore.
    pub(crate) fn wire_coordinator_guard(&self,sessions:&SessionManager)->Result<litshop_plugins::acp::OwnedTurnGuard>{
        let actor=&self.actor;
        let live=sessions.live_project_main_actor_guard(&self.coordinator_conversation,&actor.project_id,actor.project_generation,&actor.coordinator_epoch)?;
        let project=self.project.clone();let snapshot=self.snapshot.clone();
        let receipts=[self.task_agent.clone(),self.coordinator_agent.clone()];
        let check:litshop_plugins::acp::OwnedTurnGuard=std::sync::Arc::new(move||live()&&project.try_snapshot().is_ok_and(|p|p==snapshot)&&project.role_routing().is_ok_and(|routes|receipts.iter().all(|receipt|receipt.role.as_ref().is_some_and(|r|r.project_id==snapshot.id&&r.project_generation==snapshot.generation&&routes.find(&snapshot,&r.binding_id).is_some_and(|b|b.role==r.role&&b.revision==r.binding_revision&&b.profile_id==receipt.profile_id)))));
        ensure!(check(),"Coordinator or reviewed task role changed");Ok(check)
    }
    pub(crate) fn wire_association_guard(&self)->litshop_plugins::acp::OwnedTurnGuard{
        let association=self.association.clone();
        std::sync::Arc::new(move||association.scope_current())
    }
    pub fn revoke_association(&self){self.association.revoke();}
    pub fn approved_keys(&self)->&[ValidationKey]{&self.keys}
    pub(crate) fn current(&self,store:&StudyStore,coordinator_sessions:&SessionManager,verifier_sessions:&SessionManager)->bool{
        let a=&self.actor;
        (||->Result<bool>{self.project.revalidate()?;if !self.association.scope_current()||store.root()!=self.project.root().join("schedule"){return Ok(false)}
            let routes=self.project.role_routing()?;
            for receipt in [&self.task_agent,&self.coordinator_agent]{let r=receipt.role.as_ref().context("Missing role")?;
                if r.project_id!=a.project_id||r.project_generation!=a.project_generation||!routes.find(&self.snapshot,&r.binding_id).is_some_and(|b|b.role==r.role&&b.revision==r.binding_revision&&b.profile_id==receipt.profile_id){return Ok(false)}
            }
            let main=store.coordinator_progress()?.context("Coordinator unavailable")?;
            if main.phase!=CoordinatorPhase::RecordedActive||!main.actor.as_ref().is_some_and(|c|c.conversation_id==self.coordinator_conversation&&c.session_epoch==a.coordinator_epoch&&c.agent==self.coordinator_agent&&c.project_generation==a.project_generation&&c.project_id==a.project_id){return Ok(false)}
            if !main.resident_verifier.as_ref().is_some_and(|d|d.task_id==a.task_id&&d.coordinator.session_epoch==a.coordinator_epoch&&d.target_role.role==StudyAgentRole::Verifier&&d.association_revision.as_ref().is_none_or(|r|r==&self.association.revision().association_revision)){return Ok(false)}
            let d=store.dashboard()?;
            if !d.schedule.tasks.iter().any(|t|t.id==a.task_id&&t.status==TaskStatus::Running&&t.active_run.as_deref()==Some(&a.attempt_id)&&t.assigned_agent.as_ref().is_some_and(|c|c.matches(&self.task_agent)))||!d.timelines.get(&a.task_id).is_some_and(|t|t.last_run.as_deref()==Some(&a.attempt_id)&&t.last_agent.as_ref()==Some(&self.task_agent)&&t.ended_ms.is_none()){return Ok(false)}
            Ok(coordinator_sessions.project_main_status(&self.coordinator_conversation,&a.project_id,a.project_generation).is_some_and(|s|matches_agent(&s,&self.coordinator_agent,&a.coordinator_epoch))
                &&verifier_sessions.project_task_status(&a.project_id,a.project_generation,&a.task_id,&a.attempt_id).is_some_and(|s|matches_agent(&s,&self.task_agent,&a.session_epoch)))
        })().unwrap_or(false)
    }
    /// Nonblocking scheduler claim. Ownership is retained by the active
    /// task until the exact provider completion event or cancellation.
    pub(crate) fn claim(&self,store:&StudyStore,coordinator_sessions:&SessionManager,verifier_sessions:&SessionManager,route_current:&dyn Fn()->bool)->Result<Option<ResearchValidationClaim>>{
        ensure!(verifier_sessions.project_task_status(&self.actor.project_id,self.actor.project_generation,&self.actor.task_id,&self.actor.attempt_id).is_some_and(|s|s.phase==SessionPhase::Ready&&s.session_epoch==self.actor.session_epoch),"Verifier session not idle");
        claim_research_validation(self.project.bound_library(),&self.actor,&self.keys,&||route_current()&&self.current(store,coordinator_sessions,verifier_sessions))
    }
    /// Exactly one call into the trusted resident source-verifier adapter, at
    /// most four pending items. `route_current` rechecks separately approved
    /// network/source/secret policy. Core serializes in-flight batches and
    /// persists evidence by exact immutable revision. No automatic spawn.
    pub fn drain(&self,store:&StudyStore,coordinator_sessions:&SessionManager,verifier_sessions:&SessionManager,verifier:&mut dyn ReviewedResearchBatchVerifier,route_current:&dyn Fn()->bool)->Result<usize>{
        ensure!(verifier_sessions.project_task_status(&self.actor.project_id,self.actor.project_generation,&self.actor.task_id,&self.actor.attempt_id).is_some_and(|s|s.phase==SessionPhase::Ready&&s.session_epoch==self.actor.session_epoch),"Verifier session not idle");
        let mut checked=OneActorBatch{sessions:verifier_sessions,inner:verifier};
        drain_research_validation(self.project.bound_library(),&self.actor,&self.keys,&mut checked,&||route_current()&&self.current(store,coordinator_sessions,verifier_sessions))
    }
    pub fn status(&self,key:&ValidationKey)->Result<Option<ResearchValidationItem>>{
        ensure!(self.keys.contains(key)&&self.project.snapshot()?==self.snapshot,"Outside reviewed validation scope");research_validation_status(self.project.bound_library(),&self.actor.project_id,key)
    }
}
