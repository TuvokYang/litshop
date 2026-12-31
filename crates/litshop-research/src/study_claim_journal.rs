//! Canonical scheduler SQLite journal extension: claim work is not a Task.
use super::*;
use crate::claim_assessment::{self as claims,*};
use litshop_core::literature_validation::ResearchValidationActor;
#[derive(Clone,Debug,Eq,PartialEq,Serialize,Deserialize)]
#[serde(rename_all="snake_case",tag="event",deny_unknown_fields)]
pub(super) enum ClaimEvent{
    Queue{request:ClaimRequest},Admit{id:String,actor:ResearchValidationActor,prompt_sha256:String},
    Finish{id:String,assessment:ObservedClaimAssessment},Unavailable{id:String,reason:ClaimUnavailable},
}
impl Projection{
    fn claim_actor(&self,request:&ClaimRequest,actor:&ResearchValidationActor)->Result<()>{
        let main=self.coordinator.main.as_ref().context("Missing Coordinator for claim work")?;
        ensure!(main.phase==CoordinatorPhase::RecordedActive&&main.actor.as_ref().is_some_and(|a|a.project_id==actor.project_id&&a.project_generation==actor.project_generation&&a.session_epoch==actor.coordinator_epoch),"Claim actor Coordinator changed");
        ensure!(main.resident_verifier.as_ref().is_some_and(|d|d.task_id==actor.task_id&&d.coordinator.session_epoch==actor.coordinator_epoch&&d.target_role.role==crate::study_project::StudyAgentRole::Verifier),"No delegated resident verifier for claim");
        let task=self.attempt(&actor.task_id,&actor.attempt_id)?;
        ensure!(task.task.status==TaskStatus::Running&&task.timeline.last_agent.as_ref().and_then(|r|r.role.as_ref()).is_some_and(|r|r.role==crate::study_project::StudyAgentRole::Verifier&&r.project_id==actor.project_id&&r.project_generation==actor.project_generation)&&valid_id(&actor.session_epoch)&&request.project_id==actor.project_id&&request.project_generation==actor.project_generation&&request.approval_actor==*actor,"Claim actor scope unavailable");Ok(())
    }
    pub(super) fn apply_claim(&mut self,seq:u64,event:&ClaimEvent)->Result<()>{
        match event{
            ClaimEvent::Queue{request}=>{
                request.validate()?;self.claim_actor(request,&request.approval_actor)?;ensure!(self.claims.len()<claims::MAX_RECORDS&&!self.claims.contains_key(&request.id),"Claim journal capacity or duplicate ID");
                if let Some(prior)=&request.supersedes{
                    let p=self.claims.get(prior).context("Superseded claim missing")?;
                    ensure!(p.request.project_id==request.project_id&&!matches!(p.state,ClaimAssessmentState::Pending),"Cannot supersede unrelated or pending claim");
                }
                ensure!(!self.claims.values().any(|r|r.request.project_id==request.project_id&&r.request.project_generation==request.project_generation&&r.request.reference_id==request.reference_id&&r.request.source==request.source&&r.request.claim_sha256==request.claim_sha256&&r.request.quote_sha256==request.quote_sha256&&r.request.supersedes==request.supersedes&&r.request.approval_actor==request.approval_actor),"Duplicate claim request");
                self.claims.insert(request.id.clone(),ClaimAssessmentRecord{request:request.clone(),state:ClaimAssessmentState::Pending,admitted_actor:None,admitted_prompt_sha256:None,created_seq:seq,updated_seq:seq});
            },
            ClaimEvent::Admit{id,actor,prompt_sha256}=>{
                let r=self.claims.get(id).context("Unknown claim")?;
                ensure!(matches!(r.state,ClaimAssessmentState::Pending)&&!self.claims.values().any(|r|matches!(&r.state,ClaimAssessmentState::Admitted{actor:a,..} if a==actor)),"Claim already admitted or verifier busy");
                self.claim_actor(&r.request,actor)?;ensure!(claims::is_sha(prompt_sha256),"Exact reviewed prompt digest required");
                let r=self.claims.get_mut(id).unwrap();r.admitted_actor=Some(actor.clone());r.admitted_prompt_sha256=Some(prompt_sha256.clone());r.state=ClaimAssessmentState::Admitted{actor:actor.clone(),prompt_sha256:prompt_sha256.clone()};r.updated_seq=seq;
            },
            ClaimEvent::Finish{id,assessment}=>{
                let r=self.claims.get(id).context("Unknown claim")?;
                assessment.validate(id)?;
                ensure!(matches!(&r.state,ClaimAssessmentState::Admitted{actor,prompt_sha256} if actor==&assessment.actor&&prompt_sha256==&assessment.prompt_sha256)&&!self.claims.values().any(|r|matches!(&r.state,ClaimAssessmentState::Assessed{assessment:a} if a.actor==assessment.actor&&a.turn==assessment.turn)),"Claim receipt actor or turn differs/replayed");
                self.claim_actor(&r.request,&assessment.actor)?;
                let r=self.claims.get_mut(id).unwrap();r.state=ClaimAssessmentState::Assessed{assessment:assessment.clone()};r.updated_seq=seq;
            },
            ClaimEvent::Unavailable{id,reason}=>{
                let r=self.claims.get_mut(id).context("Unknown claim")?;
                let pending=matches!(r.state,ClaimAssessmentState::Pending);
                let admitted=matches!(r.state,ClaimAssessmentState::Admitted{..});
                ensure!((pending&&matches!(reason,ClaimUnavailable::SourceUnavailable|ClaimUnavailable::OwnerCancelled))||(admitted&&matches!(reason,ClaimUnavailable::DispatchUncertain|ClaimUnavailable::InvalidReply)),"Claim unavailable transition is not valid");
                r.state=ClaimAssessmentState::Unassessed{reason:*reason};r.updated_seq=seq;
            }
        }Ok(())
    }
}
impl StudyStore{
    pub(crate) fn queue_claim(&mut self,request:ClaimRequest,guard:&dyn Fn()->bool)->Result<String>{
        let id=request.id.clone();self.append_guarded(vec![Action::ClaimAssessment{operation:ClaimEvent::Queue{request}}],guard)?;Ok(id)
    }
    pub(crate) fn next_claim(&self,actor:&ResearchValidationActor)->Result<Option<ClaimRequest>>{
        self.healthy()?;Ok(self.state.claims.values().filter(|r|matches!(r.state,ClaimAssessmentState::Pending)&&r.request.approval_actor==*actor).min_by_key(|r|r.created_seq).map(|r|r.request.clone()))
    }
    pub(crate) fn claim_pending(&self,id:&str)->bool{self.healthy().is_ok()&&self.state.claims.get(id).is_some_and(|r|matches!(r.state,ClaimAssessmentState::Pending))}
    pub(crate) fn claim_pending_for_actor(&self,id:&str,actor:&ResearchValidationActor)->bool{self.healthy().is_ok()&&self.state.claims.get(id).is_some_and(|r|matches!(r.state,ClaimAssessmentState::Pending)&&r.request.approval_actor==*actor)}
    pub(crate) fn admit_claim(&mut self,id:&str,actor:ResearchValidationActor,prompt_sha256:String,guard:&dyn Fn()->bool)->Result<()>{
        self.append_guarded(vec![Action::ClaimAssessment{operation:ClaimEvent::Admit{id:id.into(),actor,prompt_sha256}}],guard)
    }
    pub(crate) fn finish_claim(&mut self,id:&str,assessment:ObservedClaimAssessment,guard:&dyn Fn()->bool)->Result<()>{
        self.append_guarded(vec![Action::ClaimAssessment{operation:ClaimEvent::Finish{id:id.into(),assessment}}],guard)
    }
    pub(crate) fn unavailable_claim(&mut self,id:&str,reason:ClaimUnavailable)->Result<()>{
        self.append(vec![Action::ClaimAssessment{operation:ClaimEvent::Unavailable{id:id.into(),reason}}])
    }
    /// Retiring a live lane must not leave a pending/admitted row eligible
    /// for a silent replay. If journal persistence itself fails, historical
    /// projection still treats the no-longer-live actor as Unassessed.
    pub(crate) fn retire_claim_if_open(&mut self,id:&str,owner_cancelled:bool)->Result<()>{
        self.healthy()?;
        let row=self.state.claims.get(id).context("Missing resident claim lane")?;
        let reason=match row.state{ClaimAssessmentState::Pending=>if owner_cancelled{ClaimUnavailable::OwnerCancelled}else{ClaimUnavailable::SourceUnavailable},ClaimAssessmentState::Admitted{..}=>ClaimUnavailable::DispatchUncertain,_=>return Ok(())};
        self.unavailable_claim(id,reason)
    }
    pub(crate) fn claim_history(&self,project:&str,after:u64,limit:usize,guard:&litshop_plugins::execution_result_guard::ResultGuard)->Result<Vec<ClaimAssessmentRecord>>{
        self.healthy()?;ensure!((1..=128).contains(&limit),"Bounded claim history required");
        let mut rows=self.state.claims.values().filter(|r|r.request.project_id==project&&r.created_seq>after).collect::<Vec<_>>();
        rows.sort_by_key(|r|r.created_seq);rows.truncate(limit);
        rows.into_iter().map(|r|{guard.check_bytes(r.request.claim.as_bytes())?;if let ClaimAssessmentState::Assessed{assessment}=&r.state{guard.check_bytes(assessment.judgment.reason.as_bytes())?;}Ok(r.clone())}).collect()
    }
}
