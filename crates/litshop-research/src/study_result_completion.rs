//! Verified completion boundary for result publication. A persistent
//! literature verifier is infrastructure, not an ordinary DAG deliverable.
//! Preserve its actual task status and exact journal provenance; never
//! manufacture success or invalidate a task to publish a report.
use super::*;
use crate::{claim_assessment::ClaimAssessmentState,study_project::StudyAgentRole};

#[derive(Clone,Debug,PartialEq,Eq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResidentResultWitness {
    pub project_id:String,
    pub task_id:String,
    pub task_revision:u64,
    pub status:TaskStatus,
    pub delegation_sequence:u64,
    // The dedicated creation-time reservation is additive. Older released
    // studies only had a reviewed resident assignment.
    #[serde(default,skip_serializing_if="Option::is_none")]
    pub reservation_sequence:Option<u64>,
    #[serde(default,skip_serializing_if="Option::is_none")]
    pub assignment_sequence:Option<u64>,
    pub coordinator_epoch:String,
    pub authority_generation:u64,
    pub attempt_count:u64,
    pub schedule_sha256:String,
}

#[derive(Clone,Debug,PartialEq,Eq)]
pub(crate) struct ResultCompletion {
    pub(crate) dashboard:StudyDashboard,
    pub(crate) resident_service:Option<ResidentResultWitness>,
}

impl Projection {
    fn result_completion(&self,project_id:&str,generation:u64,digest:&str)->Result<ResultCompletion>{
        let dashboard=self.dashboard();
        // No live attempt or unresolved task checklist. Preserve the existing
        // completed ordinary-task criterion, including dependency usability.
        ensure!(dashboard.schedule.tasks.iter().all(|t|t.active_run.is_none()&&!t.status.is_active()),
            "Stop and reap all research attempts before publication");
        ensure!(!self.claims.values().any(|r|matches!(r.state,ClaimAssessmentState::Pending|ClaimAssessmentState::Admitted{..})),
            "Retire outstanding claim assessments before publication");
        let (todos,total)=dashboard.todo_progress(None);
        ensure!(todos==total,"Research still has incomplete TODOs");
        let resident_service=if let Some(main)=self.coordinator.main.as_ref(){
            ensure!(main.project_id==project_id,"Coordinator journal belongs to another research");
            // A reserved or stopped verifier has no execution grant. The
            // verified journal retains its original delegation, current
            // reservation (if any), and separate owner assignment (if any).
            if let Some(id)=main.resident_task_id(){
                let task=self.task(id)?;
                let reservation=main.resident_reservation.as_ref();
                let binding=main.resident_verifier.as_ref();
                if reservation.is_none()&&task.task.status==TaskStatus::Invalidated{
                    // Preserve previously valid legacy owner retirement. New
                    // reservations cannot be invalidated through ordinary UI.
                    None
                }else{
                    ensure!(matches!(task.task.status,TaskStatus::Pending|TaskStatus::Cancelled|TaskStatus::Interrupted|TaskStatus::Failed),
                        "Resident service is not an ordinary completed deliverable");
                    let origin=main.delegations.get(id).context("Resident delegation unavailable")?;
                    let (actor,role)=if let Some(binding)=binding{
                        ensure!(binding.task_id==id,"Resident assignment identity differs");
                        (&binding.coordinator,&binding.target_role)
                    }else{
                        let reservation=reservation.context("Dedicated reservation missing")?;
                        ensure!(task.task.status==TaskStatus::Pending&&task.task.revision==reservation.task_revision&&task.timeline.attempt_count==0
                            &&task.timeline.last_run.is_none()&&task.timeline.ended_ms.is_none()&&task.task.last_output.is_none(),
                            "Unassigned resident reservation is not inert");
                        (&reservation.coordinator,&reservation.target_role)
                    };
                    if let Some(reservation)=reservation{
                        ensure!(reservation.task_id==id&&reservation.origin_sequence==origin.sequence&&origin.intent==DelegationIntent::ResidentVerifier
                            &&reservation.task_revision<=task.task.revision
                            &&reservation.target_role.binding_id==role.binding_id&&reservation.target_role.binding_revision==role.binding_revision
                            &&binding.is_none_or(|b|b.sequence>reservation.sequence),
                            "Dedicated reservation provenance differs");
                    }
                    ensure!(!main.phase.is_open()&&origin.target_role.role==StudyAgentRole::Verifier
                        &&role.role==StudyAgentRole::Verifier&&actor.project_id==project_id&&role.project_id==project_id
                        &&role.project_generation==actor.project_generation&&actor.project_generation<=generation
                        &&task.task.parent_id.is_none()&&task.task.dependencies.is_empty()&&task.graph_pin.is_none()
                        &&task.task.assigned_agent.as_ref().is_some_and(|a|a.binding.as_ref()==Some(&(role.binding_id.clone(),role.binding_revision)))
                        &&!dashboard.schedule.tasks.iter().any(|t|t.status!=TaskStatus::Invalidated&&(t.dependencies.iter().any(|d|d==id)||t.parent_id.as_deref()==Some(id))),
                        "Resident service is not quiescent or its exact dedicated identity changed");
                    Some(ResidentResultWitness{project_id:project_id.to_owned(),task_id:id.to_owned(),task_revision:task.task.revision,status:task.task.status,
                        delegation_sequence:origin.sequence,reservation_sequence:reservation.map(|r|r.sequence),assignment_sequence:binding.map(|r|r.sequence),
                        coordinator_epoch:actor.session_epoch.clone(),authority_generation:actor.project_generation,
                        attempt_count:task.timeline.attempt_count,schedule_sha256:digest.to_owned()})
                }
            }else{None}
        }else{None};
        let is_service=|id:&str|resident_service.as_ref().is_some_and(|r|r.task_id==id);
        let ordinary_success=|t:&StudyTask|t.status==TaskStatus::Succeeded&&t.result_usable&&t.blocked_by.is_empty();
        ensure!(dashboard.schedule.tasks.iter().any(|t|!is_service(&t.id)&&ordinary_success(t))
            &&dashboard.schedule.tasks.iter().all(|t|is_service(&t.id)||t.status==TaskStatus::Invalidated||ordinary_success(t)),
            "Research still has incomplete or stale ordinary tasks");
        Ok(ResultCompletion{dashboard,resident_service})
    }
}

impl StudyStore{
    pub(crate) fn result_completion(&self,project_id:&str,generation:u64)->Result<ResultCompletion>{
        self.healthy()?;
        self.state.result_completion(project_id,generation,&self.head.digest)
    }
}
/// Non-mutating exact verified journal read; never recovers old attempts.
/// Publication must still reacquire the exclusive idle scheduler lease and
/// compare this complete value, including the head-bound service witness.
pub(crate) fn read_result_completion(control:&Path,project_id:&str,generation:u64)->Result<ResultCompletion>{
    let view=StudyScheduleBinding::open(control)?.read(None)?;
    let (_,digest)=view.stamp();
    view.state.result_completion(project_id,generation,&digest)
}

#[cfg(test)]
mod tests{
    use super::*;
    use crate::claim_assessment::{ClaimRequest,ClaimSource,ClaimUnavailable,sha};
    use litshop_core::{AgentSourceLocator,AgentSourceSelection,literature_validation::{ValidationKey,ResearchValidationActor}};
    fn spec(title:&str)->TaskSpec{TaskSpec{title:title.into(),prompt:"Controlled result fixture".into(),dependencies:vec![],parent_id:None,prompt_config:None}}
    fn role(project:&str,generation:u64,role:StudyAgentRole)->AttemptRoleReceipt{
        AttemptRoleReceipt{project_id:project.into(),project_generation:generation,binding_id:new_id(),binding_revision:1,role,name:format!("{role:?}")}
    }
    fn agent(profile:&str,role:AttemptRoleReceipt)->AttemptAgentReceipt{
        AttemptAgentReceipt{prompt_graph:None,profile_id:profile.into(),profile_revision:1,profile_name:profile.into(),executable_sha256:"a".repeat(64),prompt_sha256:"b".repeat(64),role:Some(role)}
    }
    fn ordinary_complete(s:&mut StudyStore)->Result<String>{
        let id=s.add_task(spec("Ordinary deliverable"))?;
        let rev=s.state.task(&id)?.task.revision;
        let run=s.claim_ready(1,&BTreeMap::from([(id.clone(),rev)]))?.remove(0).run_id;
        s.mark_running(&id,&run)?;s.finish(&id,&run,TaskStatus::Succeeded,"Controlled deliverable")?;
        Ok(id)
    }
    // Exact released alpha57 event shapes, not a fabricated provider launch.
    // This is a real SQLite reducer fixture: it verifies the old archived
    // owner-assigned resident still has its original attempt/terminal state.
    fn start_legacy_resident(s:&mut StudyStore,project:&str,generation:u64)->Result<(String,String,CoordinatorActor)>{
        use coordinator::CoordinatorEvent;
        let main=agent("coordinator",role(project,generation,StudyAgentRole::Coordinator));
        let chat=new_id();
        s.append(vec![Action::Coordinator{operation:CoordinatorEvent::Reserve{project:project.into(),conversation:chat.clone(),expected:None,agent:main.clone(),auxiliary_fingerprint:None}}])?;
        let actor=CoordinatorActor{project_id:project.into(),project_generation:generation,conversation_id:chat,session_epoch:new_id(),agent:main};
        let revision=s.coordinator_progress()?.unwrap().revision;
        s.append(vec![Action::Coordinator{operation:CoordinatorEvent::Activate{expected:revision,actor:actor.clone()}}])?;
        let id=new_id();let verifier=role(project,generation,StudyAgentRole::Verifier);
        let revision=s.coordinator_progress()?.unwrap().revision;
        s.append(vec![Action::Coordinator{operation:CoordinatorEvent::Delegate{expected:revision,source:CoordinatorControl{actor:actor.clone(),turn:1,request_id:new_id(),native:None,xml:None},id:id.clone(),spec:spec("Resident verifier"),agent:TaskAgentChoice{profile_id:"verifier".into(),profile_revision:1,binding:Some((verifier.binding_id.clone(),verifier.binding_revision))},target_role:verifier.clone(),intent:DelegationIntent::OneShot}}])?;
        let task_revision=s.state.task(&id)?.task.revision;
        let revision=s.coordinator_progress()?.unwrap().revision;
        crate::study_scheduler::tests::append_legacy_fixture(s,&[
            Action::Coordinator{operation:CoordinatorEvent::ResidentVerifier{expected:revision,previous:None,actor:actor.clone(),task:id.clone(),task_revision,target_role:verifier.clone(),association_revision:Some("c".repeat(64)),owner_renewal:false}}]);
        let run=new_id();
        crate::study_scheduler::tests::append_legacy_fixture(s,&[
            Action::Claim{id:id.clone(),expected:task_revision,run:run.clone(),dependencies:vec![],resident_binding:None},
            Action::Running{id:id.clone(),run:run.clone(),agent:Some(agent("verifier",verifier)),descriptor_reviewed:false}]);
        Ok((id,run,actor))
    }
    fn close(s:&mut StudyStore)->Result<()>{
        let revision=s.coordinator_progress()?.unwrap().revision;
        s.append(vec![Action::Coordinator{operation:coordinator::CoordinatorEvent::Close{expected:revision}}])
    }
    fn queued(s:&mut StudyStore,actor:&CoordinatorActor,task:&str,run:&str)->Result<(String,ResearchValidationActor)>{
        let unit=new_id();let claim="Controlled claim".to_owned();let id=new_id();
        let approval_actor=ResearchValidationActor{project_id:actor.project_id.clone(),project_generation:actor.project_generation,task_id:task.into(),attempt_id:run.into(),session_epoch:new_id(),coordinator_epoch:actor.session_epoch.clone()};
        let request=ClaimRequest{id:id.clone(),project_id:actor.project_id.clone(),project_generation:actor.project_generation,reference_id:new_id(),
            source_key:ValidationKey{unit_id:unit.clone(),revision:1,manifest_sha256:"d".repeat(64)},
            source:ClaimSource::Plaintext{selection:AgentSourceSelection{unit_id:unit,revision:1,locator:AgentSourceLocator::AttachmentUtf8{attachment_id:new_id(),version:1,sha256:"e".repeat(64)},offset:0,length:8}},
            approval_actor:approval_actor.clone(),claim_sha256:sha(claim.as_bytes()),claim,quote_sha256:"f".repeat(64),supersedes:None};
        s.queue_claim(request,&||true)?;Ok((id,approval_actor))
    }
    #[test]
    fn legacy_resident_state_is_not_success_and_open_claims_or_ordinary_pending_block()->Result<()>{
        let d=tempfile::tempdir()?;let mut s=StudyStore::create(d.path(),"Witness","")?;let project=new_id();
        let _ordinary=ordinary_complete(&mut s)?;
        let (resident,run,actor)=start_legacy_resident(&mut s,&project,1)?;
        assert!(s.result_completion(&project,1).is_err());
        let (claim,approval)=queued(&mut s,&actor,&resident,&run)?;
        s.admit_claim(&claim,approval,"1".repeat(64),&||true)?;
        s.finish(&resident,&run,TaskStatus::Cancelled,"Worker acknowledged stop")?;
        assert!(s.result_completion(&project,1).is_err(),"Coordinator must close");
        close(&mut s)?;
        assert!(s.result_completion(&project,1).is_err(),"Unsettled claim must block");
        s.unavailable_claim(&claim,ClaimUnavailable::DispatchUncertain)?;
        let completion=s.result_completion(&project,1)?;
        let witness=completion.resident_service.as_ref().context("Missing resident witness")?;
        assert_eq!(witness.task_id,resident);assert_eq!(witness.status,TaskStatus::Cancelled);assert_eq!(witness.attempt_count,1);
        assert_eq!(completion.dashboard.task_progress(),(1,2),"Never report service as ordinary success");
        assert!(s.result_completion(&new_id(),1).is_err());
        drop(s);
        assert_eq!(read_result_completion(d.path(),&project,1)?,completion);
        let mut s=StudyStore::open(d.path())?;
        assert_eq!(s.result_completion(&project,1)?,completion);
        s.add_task(spec("Unfinished ordinary task"))?;
        assert!(s.result_completion(&project,1).is_err());
        Ok(())
    }
    #[cfg(target_os="linux")]
    #[test]
    #[ignore="actual owner result controller and .lit publication, requires verified local workspace filesystem"]
    fn stopped_legacy_resident_result_publication_preserves_terminal_seal()->Result<()> {
        use crate::{research_result::{ResearchResultManifest,ResultFileRole},research_result_controller::{ArchiveProject,ArchiveLifetime},
            research_result_service::{ArchiveRequest,ArchiveFileRequest,ArchiveConfirmation,ArchiveCommitOutcome},study_project::StudyProject};
        let base=std::env::var_os("LITSHOP_TEST_ARCHIVE_EXT_ROOT").context("Verified test-only filesystem required")?;
        let d=tempfile::tempdir_in(base)?;let mut lib=litshop_core::Library::open(d.path().join("library"))?;
        let project=StudyProject::create(&d.path().join("studies"),lib.root(),"Resident result","")?;
        let p=project.snapshot()?;let schedule=project.root().join("schedule");fs::create_dir(&schedule)?;
        let mut s=StudyStore::create(&schedule,"Resident result","")?;
        let _ordinary=ordinary_complete(&mut s)?;
        let (resident,run,_actor)=start_legacy_resident(&mut s,&p.id,p.generation)?;
        s.finish(&resident,&run,TaskStatus::Cancelled,"Worker acknowledged stop")?;close(&mut s)?;
        let before=s.result_completion(&p.id,p.generation)?;
        drop(s);
        fs::write(project.workspace().join("report.md"),b"# Verified ordinary deliverable")?;
        let life=ArchiveLifetime::default();let guard=life.guard();
        let inspection=ArchiveProject::inspect(lib.root(),project.root(),&guard)?;
        let stage=inspection.prepare(&lib,ArchiveRequest{title:"Result with resident history".into(),selected:vec![ArchiveFileRequest{path:"report.md".into(),role:ResultFileRole::FinalReport}],remote_snapshot:None},true,&guard,&||true)?;
        let preview=stage.view().preview.clone();let witness=preview.contents.resident_service.as_ref().context("Missing staged resident proof")?;
        assert_eq!(Some(witness),before.resident_service.as_ref());assert_eq!(witness.task_id,resident);
        let task=preview.contents.tasks.iter().find(|t|t.id==resident).context("Missing actual task")?;
        assert_eq!(task.status,TaskStatus::Cancelled);assert_eq!(task.run_id.as_deref(),Some(run.as_str()));assert!(task.ended_ms.is_some());
        let receipt=ArchiveConfirmation{candidate_unit_id:preview.unit_id.clone(),review_sha256:stage.view().review_sha256.clone(),approved:true};
        let ArchiveCommitOutcome::Published{selection}=stage.confirm(&mut lib,receipt,&||true)? else{anyhow::bail!("Publication did not commit")};
        let result=ResearchResultManifest::from_unit(&lib.load(&selection.selected_unit_id)?)?;
        assert_eq!(result.contents,preview.contents);
        assert_eq!(read_result_completion(&schedule,&p.id,p.generation)?,before,"Never invalidate or modify the actual resident journal");
        let package=d.path().join("result.lit");lib.export_lit(&selection.selected_unit_id,&package)?;
        let mut restored=litshop_core::Library::open(d.path().join("restored"))?;
        let id=restored.import_lit(&package)?;assert_eq!(ResearchResultManifest::from_unit(&restored.load(&id)?)?,result);
        Ok(())
    }
}
