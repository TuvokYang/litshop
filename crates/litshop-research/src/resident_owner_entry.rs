//! Production host entry for a single Coordinator-owned persistent verifier.
//! Selecting an ordinary role or reading a view never launches a task, opens
//! a source route, or upgrades a detached/reference/graph scope.
use super::*;
use crate::study_project::{StudySnapshot as ProjectSnapshot,ReferenceStatus};
use crate::study_scheduler::CoordinatorActor;
use crate::reviewed_doi_source::DoiSourceReview;
pub use litshop_capture::IdentifierProvider as NativeResidentDoiProvider;
use litshop_capture::IdentifierProvider;
use litshop_plugins::agent_profiles::{AgentRegistry,default_registry_path};
use litshop_network::{ProxyTarget,resolve_device_route};

#[derive(Clone,Debug,Eq,PartialEq)]
pub struct NativeResidentChoice{pub task_id:String,pub task_revision:u64,pub title:String,pub profile_name:String,pub status:TaskStatus,pub renewal_required:bool,pub can_renew:bool,pub reservation_rebind:bool}
#[derive(Clone,Debug,Eq,PartialEq)]
pub struct NativeResidentReferenceChoice{
    pub reference_id:String,pub title:String,pub unit_id:String,pub revision:u64,
    /// Present for a reviewed source set; unreviewed display choices omit hash.
    pub manifest_sha256:Option<String>,
}
fn references(snapshot:&ProjectSnapshot,association:Option<&ResidentAssociationLease>)->Vec<NativeResidentReferenceChoice>{
    snapshot.references.iter().filter_map(|r|{
        let v=r.current()?;if v.status!=ReferenceStatus::Attached||v.literature.result_seal_sha256.is_some(){return None}
        let pin=association.and_then(|a|a.revision().references.iter().find(|p|p.reference_id==r.id&&p.key.unit_id==v.literature.unit_id&&p.key.revision==v.literature.revision));
        if association.is_some()&&pin.is_none(){return None}
        Some(NativeResidentReferenceChoice{reference_id:r.id.clone(),title:v.literature.title.clone(),unit_id:v.literature.unit_id.clone(),revision:v.literature.revision,manifest_sha256:pin.map(|p|p.key.manifest_sha256.clone())})
    }).collect()
}
fn live_coordinator(s:&RunnerState,p:&ProjectSnapshot,ready:bool)->Result<CoordinatorActor>{
    ensure!(!s.faulted,"Research scheduler unavailable");
    let main=s.store.coordinator_progress()?.context("No Coordinator journal")?;
    let actor=main.actor.as_ref().context("No recorded Coordinator actor")?;
    ensure!(main.phase==crate::study_scheduler::CoordinatorPhase::RecordedActive&&actor.project_id==p.id&&actor.project_generation==p.generation,"Current Coordinator is required");
    let sessions=s.native_owner.as_ref().context("No native owner")?.coordinator_sessions();
    let status=(if ready{sessions.project_main_ready_status(&actor.conversation_id,&p.id,p.generation,&actor.session_epoch)}
        else{sessions.project_main_status(&actor.conversation_id,&p.id,p.generation)}).context("No exact Coordinator session for requested readiness")?;
    ensure!(status.session_epoch==actor.session_epoch&&status.remote_id.is_some()&&status.binding.profile_id==actor.agent.profile_id&&status.binding.profile_revision==actor.agent.profile_revision&&status.binding.executable_sha256==actor.agent.executable_sha256&&if ready{status.phase==SessionPhase::Ready&&status.active_turn.is_none()}else{matches!(status.phase,SessionPhase::Ready|SessionPhase::Running)},"Exact live Coordinator unavailable");
    Ok(actor.clone())
}
fn association_is_current(project:&StudyProject,p:&ProjectSnapshot,association:&ResidentAssociationLease)->bool{association.belongs_to(project,p)&&association.current()}
fn standalone(s:&RunnerState,t:&StudyTask,schedule:&crate::study_scheduler::StudySnapshot)->bool{
    t.parent_id.is_none()&&t.dependencies.is_empty()&&t.active_run.is_none()&&t.blocked_by.is_empty()
        // A persistent service cannot fulfill an ordinary one-shot DAG
        // dependency. Require an independent verifier delegation, not a
        // graph-pinned or dependency-bearing ordinary verification task.
        &&!schedule.tasks.iter().any(|other|other.dependencies.contains(&t.id))
        &&s.store.task_graph_pin(&t.id).is_ok_and(|pin|pin.is_none())
}
/// Inert one-use launch review; the actual reviewed program/config is the
/// existing scheduled task review, not a new provider/worker mechanism.
pub struct NativeResidentLaunchReview{
    owner:Arc<()>,project:StudyProject,snapshot:ProjectSnapshot,coordinator:CoordinatorActor,
    association:ResidentAssociationLease,attempt:StudyAttemptReview,references:Vec<String>,visible:Vec<NativeResidentReferenceChoice>,marker_sequence:u64,
}
impl NativeResidentLaunchReview{
    pub fn project_id(&self)->&str{&self.snapshot.id}
    pub fn project_generation(&self)->u64{self.snapshot.generation}
    pub fn coordinator_epoch(&self)->&str{&self.coordinator.session_epoch}
    pub fn task(&self)->&StudyTask{self.attempt.task()}
    pub fn launch(&self)->&AgentLaunchReview{self.attempt.launch()}
    pub fn prompt(&self)->&str{self.attempt.prompt()}
    pub fn references(&self)->&[NativeResidentReferenceChoice]{&self.visible}
    pub fn association_revision(&self)->&str{&self.association.revision().association_revision}
}
pub struct NativeResidentRenewalReview{
    owner:Arc<()>,project:StudyProject,snapshot:ProjectSnapshot,coordinator:CoordinatorActor,
    association:ResidentAssociationLease,task:NativeResidentChoice,visible:Vec<NativeResidentReferenceChoice>,prior_sequence:u64,
}
impl NativeResidentRenewalReview{
    pub fn project_id(&self)->&str{&self.snapshot.id}
    pub fn project_generation(&self)->u64{self.snapshot.generation}
    pub fn coordinator_epoch(&self)->&str{&self.coordinator.session_epoch}
    pub fn task(&self)->&NativeResidentChoice{&self.task}
    pub fn is_reservation_rebind(&self)->bool{self.task.reservation_rebind}
    pub fn references(&self)->&[NativeResidentReferenceChoice]{&self.visible}
    pub fn association_revision(&self)->&str{&self.association.revision().association_revision}
}
pub(crate) struct NativeResidentPendingStart{
    project:StudyProject,snapshot:ProjectSnapshot,coordinator:CoordinatorActor,association:ResidentAssociationLease,
    task:String,run:String,references:Vec<String>,route:Arc<dyn Fn()->bool+Send+Sync>,
}
#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub enum NativeResidentOwnerPhase{Opening,Idle,NeedsSourceReview,Working,Stopping,StartupFailed,Blocked,Stopped}
#[derive(Clone,Debug,Eq,PartialEq)]
pub struct NativeResidentOwnerView{
    pub project_id:String,pub project_generation:u64,pub task_id:String,pub task_revision:u64,
    pub title:String,pub attempt_id:Option<String>,pub actor:Option<ResearchValidationActor>,pub phase:NativeResidentOwnerPhase,
    pub references:Vec<NativeResidentReferenceChoice>,pub association_revision:Option<String>,
    pub provider:Option<IdentifierProvider>,pub local_only:bool,
}
impl StudyRunner{
    pub fn native_resident_references(&self,project:&StudyProject)->Result<Vec<NativeResidentReferenceChoice>>{
        let p=project.try_snapshot()?;let s=self.state();ensure!(s.store.root()==project.root().join("schedule"),"Different research");
        Ok(references(&p,None))
    }
    /// Read-only actor observation: does not consume or invalidate a
    /// Coordinator composer/control nonce in the native owner UI.
    pub fn native_resident_coordinator_epoch(&self,project:&StudyProject)->Result<Option<String>>{
        let p=project.try_snapshot()?;let s=self.state();ensure!(s.store.root()==project.root().join("schedule")&&!s.faulted,"Different or faulted research");
        let _=s.store.coordinator_progress()?;
        Ok(live_coordinator(s,&p,false).ok().map(|a|a.session_epoch))
    }
    pub fn native_resident_choices(&self,project:&StudyProject)->Result<Vec<NativeResidentChoice>>{
        let p=project.try_snapshot()?;let s=self.state();ensure!(s.store.root()==project.root().join("schedule")&&!s.faulted,"Different or faulted research");
        if s.native_resident_start.is_some()||s.active.values().any(|a|a.resident.is_some()){return Ok(vec![])}
        let Some(main)=s.store.coordinator_progress()?else{return Ok(vec![])};
        let Ok(actor)=live_coordinator(s,&p,true)else{return Ok(vec![])};
        let schedule=s.store.snapshot()?;
        let routes=project.role_routing()?;let registry=AgentRegistry::load(&default_registry_path()?)?;
        let mut out=vec![];
        for t in &schedule.tasks{
            if main.resident_task_id()!=Some(t.id.as_str()){continue}
            let Some(choice)=t.assigned_agent.as_ref()else{continue};let Some((id,rev))=choice.binding.as_ref()else{continue};
            let Some(role)=routes.find(&p,id)else{continue};if role.role!=StudyAgentRole::Verifier||role.revision!=*rev||role.profile_id!=choice.profile_id||!standalone(s,t,&schedule){continue}
            let Some(profile)=registry.profiles.iter().find(|p|p.id==choice.profile_id&&p.revision==choice.profile_revision&&role.role.allows_profile(p))else{continue};
            let name=if s.sessions.result_guard().check_bytes(profile.name.as_bytes()).is_ok(){profile.name.clone()}else{"Verifier".into()};
            let Some(origin)=main.delegations.get(&t.id)else{continue};if origin.target_role.role!=StudyAgentRole::Verifier{continue}
            let (renewal,rebind)=if let Some(old)=&main.resident_verifier{
                if old.task_id!=t.id{continue}
                if !matches!(t.status,TaskStatus::Pending|TaskStatus::Interrupted|TaskStatus::Failed|TaskStatus::Cancelled){continue}
                (t.status!=TaskStatus::Pending||old.coordinator!=actor||old.target_role.project_generation!=p.generation||old.association_revision.is_none(),false)
            }else{
                let Some(reserved)=&main.resident_reservation else{continue};
                if origin.intent!=crate::study_scheduler::DelegationIntent::ResidentVerifier||reserved.task_id!=t.id||reserved.origin_sequence!=origin.sequence||t.status!=TaskStatus::Pending||t.revision!=reserved.task_revision||reserved.target_role.binding_id!=role.id||reserved.target_role.binding_revision!=role.revision{continue}
                let changed=reserved.coordinator!=actor||reserved.target_role.project_generation!=p.generation;
                (changed,changed)
            };
            out.push(NativeResidentChoice{task_id:t.id.clone(),task_revision:t.revision,title:t.title.clone(),profile_name:name,status:t.status,renewal_required:renewal,can_renew:main.resident_verifier.is_some()||rebind,reservation_rebind:rebind});
        }
        ensure!(out.len()<=64,"Too many standalone verifier delegations; reduce the candidate set through the Coordinator");
        Ok(out)
    }
    pub fn prepare_native_resident_launch(&mut self,project:&StudyProject,task_id:&str,expected_revision:u64,reference_ids:Vec<String>,allow_profile_auth:bool)->Result<NativeResidentLaunchReview>{
        self.native_owner(project)?;
        ensure!(self.state().native_resident.is_none()&&self.native_resident_choices(project)?.iter().any(|t|t.task_id==task_id&&t.task_revision==expected_revision&&!t.renewal_required),"No eligible explicitly reviewed standalone Verifier; renew the existing resident if needed");
        let snapshot=project.try_snapshot()?;let association=ResidentAssociationLease::prepare(project,&snapshot,&reference_ids,true)?;
        let s=self.state();let coordinator=live_coordinator(s,&snapshot,true)?;
        let schedule=s.store.snapshot()?;let t=schedule.tasks.iter().find(|t|t.id==task_id&&t.revision==expected_revision).context("Verifier changed")?;
        let choice=t.assigned_agent.as_ref().context("Verifier has no assignment")?;let (binding_id,binding_rev)=choice.binding.as_ref().context("Verifier role missing")?;
        let binding=project.role_routing()?.find(&snapshot,binding_id).context("Assigned role unavailable")?.clone();
        ensure!(binding.role==StudyAgentRole::Verifier&&binding.revision==*binding_rev&&binding.profile_id==choice.profile_id,"Verifier role changed");
        let registry_path=default_registry_path()?;let registry=AgentRegistry::load(&registry_path)?;
        let profile=registry.profiles.iter().find(|p|p.id==choice.profile_id&&p.revision==choice.profile_revision&&binding.role.allows_profile(p)).context("Reviewed Verifier profile unavailable")?;
        let main=s.store.coordinator_progress()?.context("Missing dedicated resident reservation")?;
        let marker_sequence=if let Some(old)=&main.resident_verifier{
            ensure!(old.association_revision.as_deref()==Some(association.revision().association_revision.as_str()),"Reviewed renewed association has changed; review renewal again");old.sequence
        }else{let reserved=main.resident_reservation.as_ref().context("No dedicated reservation")?;ensure!(reserved.task_id==task_id&&reserved.coordinator==coordinator&&reserved.task_revision==expected_revision,"Reservation requires explicit owner rebind");reserved.sequence};
        let mut attempt=self.review_with_profile_auth(task_id,profile.review()?,allow_profile_auth)?.with_agent_role(project.clone(),binding,registry_path)?.with_resident_literature_verifier()?;
        s.sessions.result_guard().check_json(&serde_json::to_value(&attempt.launch().profile().args)?)?;
        s.sessions.result_guard().check_bytes(attempt.prompt().as_bytes())?;
        attempt.resident_association=Some(association.clone());
        let visible=references(&snapshot,Some(&association));
        Ok(NativeResidentLaunchReview{owner:s.owner.clone(),project:project.clone(),snapshot,coordinator,association,attempt,references:reference_ids,visible,marker_sequence})
    }
    pub fn start_native_resident_launch(&mut self,review:NativeResidentLaunchReview,approved:bool)->Result<String>{
        let s=self.state();let task=review.attempt.task().id.clone();
        ensure!(approved&&Arc::ptr_eq(&s.owner,&review.owner)&&s.native_resident_start.is_none()&&s.native_resident.is_none()&&association_is_current(&review.project,&review.snapshot,&review.association)&&live_coordinator(s,&review.snapshot,true)?==review.coordinator
            &&self.native_resident_choices(&review.project)?.iter().any(|t|t.task_id==task&&t.task_revision==review.attempt.task().revision&&!t.renewal_required)&&s.store.coordinator_progress()?.is_some_and(|m|m.resident_verifier.as_ref().map(|r|r.sequence).or_else(||m.resident_reservation.as_ref().map(|r|r.sequence))==Some(review.marker_sequence)),"Resident launch approval or reviewed scope changed");
        s.sessions.result_guard().check_json(&serde_json::to_value(&review.attempt.launch().profile().args)?)?;
        s.sessions.result_guard().check_bytes(review.attempt.prompt().as_bytes())?;
        let profile=review.attempt.launch().profile().id.clone();let expected=review.attempt.launch().network_route().clone();
        let route:Arc<dyn Fn()->bool+Send+Sync>=Arc::new(move||resolve_device_route(&ProxyTarget::Agent(profile.clone())).is_ok_and(|r|r==expected));
        ensure!(route(),"Reviewed Verifier route changed");
        // Same scheduled actor allocator and durable attempt claim. No new
        // Task and no extra process launch for any bibliographic work item.
        let run=match self.approve(review.attempt,true){
            Ok(run)=>run,
            Err(e)=>{if self.state().store.coordinator_progress().ok().flatten().and_then(|m|m.resident_verifier).is_some_and(|r|r.task_id==task){self.state_mut().native_resident_start_failed=Some(task);}return Err(e)}
        };
        self.state_mut().native_resident_start_failed=None;
        self.state_mut().native_resident_start=Some(NativeResidentPendingStart{project:review.project,snapshot:review.snapshot,coordinator:review.coordinator,association:review.association,task,run:run.clone(),references:review.references,route});
        Ok(run)
    }
    /// Normal scheduler tick: once the exact approved child reaches actual
    /// Ready, attach a bounded scope to that same actor automatically. Until
    /// then no source/claim/provider prompt is dispatched by this driver.
    pub(in crate::study_runner) fn poll_native_resident_start(&mut self)->bool{
        let Some(start)=self.state_mut().native_resident_start.take()else{return false};
        let s=self.state();let current=(start.route)()&&start.association.belongs_to(&start.project,&start.snapshot)&&start.association.scope_current()&&live_coordinator(s,&start.snapshot,false).is_ok_and(|a|a==start.coordinator)
            &&s.active.get(&start.run).is_some_and(|a|a.task_id==start.task&&a.current(&s.store,&start.run)&&a.resident.is_some()&&!matches!(a.phase,Phase::Closing{..}));
        if !current{
            let cancel=s.active.get(&start.run).is_some_and(|a|!matches!(a.phase,Phase::Closing{..}));
            self.state_mut().native_resident_start_failed=Some(start.task.clone());
            if cancel{let _=self.cancel(&start.task,&start.run);}return true;
        }
        if !matches!(s.active.get(&start.run).map(|a|&a.phase),Some(Phase::ResidentIdle)){self.state_mut().native_resident_start=Some(start);return false;}
        if !start.association.current(){self.state_mut().native_resident_start_failed=Some(start.task.clone());let _=self.cancel(&start.task,&start.run);return true;}
        let result=(||->Result<()>{let r=self.prepare_native_resident_pump(&start.project,&start.task,&start.run,start.references)?;ensure!(r.association_revision()==start.association.revision(),"Approved references changed during start");self.start_native_resident_pump(r,true,start.route.clone())})();
        if result.is_err(){self.state_mut().native_resident_start_failed=Some(start.task.clone());let _=self.cancel(&start.task,&start.run);}
        true
    }
    pub fn prepare_native_resident_renewal(&mut self,project:&StudyProject,reference_ids:Vec<String>)->Result<NativeResidentRenewalReview>{
        self.native_owner(project)?;
        let main=self.state().store.coordinator_progress()?.context("No persistent verifier to renew")?;let target=main.resident_task_id().context("No dedicated resident reservation")?;
        let task=self.native_resident_choices(project)?.into_iter().find(|t|t.task_id==target&&t.can_renew).context("No explicit same-task resident renewal is available")?;
        let prior_sequence=main.resident_verifier.as_ref().map(|r|r.sequence).or_else(||main.resident_reservation.as_ref().map(|r|r.sequence)).context("Resident binding missing")?;
        // Before first launch, rebind only the reservation. No references or
        // source/route approval may be retained by this operation.
        ensure!(!task.reservation_rebind||reference_ids.is_empty(),"Reservation rebind is actor-only; review references with the subsequent separate launch");
        let snapshot=project.try_snapshot()?;let association=ResidentAssociationLease::prepare(project,&snapshot,&reference_ids,true)?;
        let s=self.state();let coordinator=live_coordinator(s,&snapshot,true)?;let visible=references(&snapshot,Some(&association));
        ensure!(task.renewal_required||main.resident_verifier.as_ref().is_some_and(|r|r.association_revision.as_deref()!=Some(association.revision().association_revision.as_str())),"Resident review has no changed scope or terminal attempt");
        Ok(NativeResidentRenewalReview{owner:s.owner.clone(),project:project.clone(),snapshot,coordinator,association,task,visible,prior_sequence})
    }
    pub fn approve_native_resident_renewal(&mut self,review:NativeResidentRenewalReview,approved:bool)->Result<String>{
        let s=self.state();ensure!(approved&&Arc::ptr_eq(&s.owner,&review.owner)&&s.native_resident_start.is_none()&&association_is_current(&review.project,&review.snapshot,&review.association)&&live_coordinator(s,&review.snapshot,true)?==review.coordinator
            &&self.native_resident_choices(&review.project)?.iter().any(|t|t==&review.task)&&s.store.coordinator_progress()?.is_some_and(|m|m.resident_task_id()==Some(review.task.task_id.as_str())&&m.resident_verifier.as_ref().map(|r|r.sequence).or_else(||m.resident_reservation.as_ref().map(|r|r.sequence))==Some(review.prior_sequence)),"Resident renewal/rebind review is stale");
        let task=if review.task.reservation_rebind{
            ensure!(review.visible.is_empty(),"Resident reservation rebind cannot grant a source");
            let s=self.state_mut();let coordinator=s.native_owner.as_ref().context("Live Coordinator unavailable")?.coordinator_sessions();
            s.store.rebind_resident_reservation(&review.project,&review.snapshot,coordinator,&review.task.task_id,review.task.task_revision,review.prior_sequence,true,&||true)?
        }else{self.renew_native_resident_task(&review.project,&review.snapshot,&review.association,true,&||true)?};
        ensure!(task==review.task.task_id,"Unexpected resident renewal task");Ok(task)
    }
    pub fn native_resident_owner_view(&self,project:&StudyProject)->Result<Option<NativeResidentOwnerView>>{
        let p=project.try_snapshot()?;let s=self.state();ensure!(s.store.root()==project.root().join("schedule"),"Different research");
        let Some(binding)=s.store.coordinator_progress()?.and_then(|m|m.resident_verifier)else{return Ok(None)};
        let t=s.store.snapshot()?.tasks.into_iter().find(|t|t.id==binding.task_id).context("Resident task unavailable")?;
        let mut v=NativeResidentOwnerView{project_id:p.id.clone(),project_generation:p.generation,task_id:t.id.clone(),task_revision:t.revision,title:t.title,attempt_id:None,actor:None,phase:NativeResidentOwnerPhase::Stopped,references:vec![],association_revision:binding.association_revision,provider:None,local_only:false};
        // Actual child may still be Closing after a successful stop request
        // removed the event driver. Retain the exact attempt and don't label
        // it stopped or permit another launch until normal actor reap.
        if let Some((run,_))=s.active.iter().find(|(_,a)|a.task_id==t.id&&a.resident.is_some()&&(matches!(a.phase,Phase::Closing{..})||(s.native_resident_start.is_none()&&s.native_resident.is_none()))){
            v.attempt_id=Some(run.clone());v.phase=NativeResidentOwnerPhase::Stopping;return Ok(Some(v))
        }
        if let Some(start)=s.native_resident_start.as_ref().filter(|r|r.task==t.id){
            v.attempt_id=Some(start.run.clone());v.phase=if start.association.scope_current(){NativeResidentOwnerPhase::Opening}else{NativeResidentOwnerPhase::Blocked};v.references=references(&start.snapshot,Some(&start.association));v.association_revision=Some(start.association.revision().association_revision.clone());return Ok(Some(v));
        }
        if let Some(driver)=s.native_resident.as_ref().filter(|r|r.pump.task==t.id){
            v.references=references(&driver.pump.snapshot,Some(&driver.pump.association));v.association_revision=Some(driver.pump.association.revision().association_revision.clone());v.local_only=driver.local_only;v.provider=driver.doi_source.as_ref().map(|d|d.provider());
            v.attempt_id=Some(driver.pump.run.clone());
            if driver.blocked||!(driver.route)()||!driver.pump.association.scope_current(){v.phase=NativeResidentOwnerPhase::Blocked;return Ok(Some(v));}
            let Some(a)=s.active.get(&driver.pump.run).filter(|a|a.current(&s.store,&driver.pump.run))else{v.phase=NativeResidentOwnerPhase::Blocked;return Ok(Some(v))};
            let Some(status)=s.sessions.project_task_status(&driver.pump.snapshot.id,driver.pump.snapshot.generation,&t.id,&driver.pump.run)else{v.phase=NativeResidentOwnerPhase::Blocked;return Ok(Some(v))};
            let coordinator=live_coordinator(s,&driver.pump.snapshot,false);
            if let (Ok(actor),Some(resident))=(coordinator,a.resident.as_ref()){if actor.session_epoch==resident.coordinator_epoch&&matches!(status.phase,SessionPhase::Ready|SessionPhase::Running)&&status.remote_id.is_some(){
                v.actor=Some(ResearchValidationActor{project_id:p.id.clone(),project_generation:p.generation,task_id:t.id.clone(),attempt_id:driver.pump.run.clone(),session_epoch:status.session_epoch,coordinator_epoch:actor.session_epoch});
            }}
            if v.actor.is_none(){v.phase=NativeResidentOwnerPhase::Blocked;}
            else if matches!(driver.pump.pending.as_ref(),Some(PumpPending::Sources{evidence:None,..}))&&!driver.local_only&&driver.doi_source.is_none(){v.phase=NativeResidentOwnerPhase::NeedsSourceReview;}
            else if driver.pump.pending.is_some()||driver.claim_lane.is_some()||matches!(a.phase,Phase::Waiting{..}){v.phase=NativeResidentOwnerPhase::Working;}
            else{v.phase=NativeResidentOwnerPhase::Idle;}
        }
        if s.faulted{v.phase=NativeResidentOwnerPhase::Blocked;return Ok(Some(v));}
        if v.phase==NativeResidentOwnerPhase::Stopped&&s.native_resident_start_failed.as_deref()==Some(t.id.as_str()){v.phase=NativeResidentOwnerPhase::StartupFailed;}
        Ok(Some(v))
    }
    pub fn prepare_native_resident_doi_review(&self,provider:IdentifierProvider)->Result<DoiSourceReview>{
        let d=self.state().native_resident.as_ref().context("No resident source review")?;
        let offer=self.native_resident_pending_offer().context("No unresolved exact source offer")?;
        DoiSourceReview::prepare(&d.pump.project,&d.pump.snapshot,&d.pump.reference_ids,&offer.actor,provider)
    }
    pub fn approve_native_resident_doi_review(&mut self,review:DoiSourceReview,approved:bool)->Result<()>{
        ensure!(approved,"Explicit source disclosure approval required");let lease=review.approve(true)?;self.attach_native_resident_doi_source(lease,true)
    }
    pub fn enable_native_resident_local_only(&mut self,approved:bool)->Result<()>{
        let d=self.state_mut().native_resident.as_mut().context("No resident scope")?;
        ensure!(approved&&!d.blocked&&(d.route)()&&d.pump.association.current()&&d.doi_source.is_none()&&d.doi_job.is_none()&&!d.local_only,"Local-only reviewed scope unavailable");
        d.local_only=true;Ok(())
    }
    pub fn stop_native_resident_exact(&mut self,project:&StudyProject,expected:&NativeResidentOwnerView,approved:bool)->Result<()>{
        let current=self.native_resident_owner_view(project)?.context("Resident unavailable")?;
        ensure!(approved&&current.project_id==expected.project_id&&current.project_generation==expected.project_generation&&current.task_id==expected.task_id&&current.task_revision==expected.task_revision&&current.attempt_id.is_some()&&current.attempt_id==expected.attempt_id&&current.association_revision==expected.association_revision&&current.actor==expected.actor,"Resident stop review changed");
        self.stop_native_resident_owner(true)
    }
    pub fn stop_native_resident_owner(&mut self,approved:bool)->Result<()>{
        ensure!(approved,"Explicit resident stop required");
        if let Some(start)=self.state_mut().native_resident_start.take(){
            start.association.revoke();
            if self.state().active.contains_key(&start.run){if let Err(e)=self.cancel(&start.task,&start.run){self.state_mut().native_resident_start=Some(start);return Err(e)}}
        }
        self.stop_native_resident_pump(true)?;
        // A failed automatic startup may already have retired its pending
        // driver. The scheduler still owns the exact live attempt; do not
        // make an orphaned child impossible to stop.
        let orphan=self.state().active.iter().find(|(_,a)|a.resident.is_some()&&!matches!(a.phase,Phase::Closing{..})).map(|(run,a)|(a.task_id.clone(),run.clone()));
        if let Some((task,run))=orphan{self.cancel(&task,&run)?;}
        Ok(())
    }
}

#[cfg(all(test,unix))]
mod tests{
    use super::*;
    use crate::{native_research_owner::NativeMainAction,study_scheduler::MainWorkflowSelection,claim_assessment::{ClaimSource,ClaimGrade}};
    use litshop_core::{Library,Metadata,AgentSourceLocator,AgentSourceSelection,literature_validation::{research_validation_status,research_validation_key,ValidationState}};
    use litshop_plugins::agent_profiles::{AgentProfile,ResearchAccess,ResearchTransport};
    #[test]
    #[ignore="isolated local Python ACP owner fixture; fresh XDG_CONFIG_HOME litshop-resident-fixture-* required"]
    fn actual_native_owner_first_resident_launch_local_scope_claim_stop_and_same_task_renewal()->Result<()>{
        let td=tempfile::tempdir()?;let base=td.path();let mut library=Library::open(base.join("library"))?;
        let project=StudyProject::create(&base.join("studies"),library.root(),"Resident owner entry","")?;
        let id=library.create_with_metadata("No DOI fixture",Metadata{creators:vec!["Fixture Author".into()],date:Some("2024".into()),publication:Some("Fixture Journal".into()),..Default::default()})?;
        let quote="The synthetic measurement was 42.";let original=base.join("excerpt.txt");std::fs::write(&original,quote)?;library.add_attachment(&id,&original)?;
        let m=library.load(&id)?;let a=m.attachments[0].clone();
        let mut p=project.link(project.snapshot()?.generation,crate::study_project::LiteratureSnapshot::from_manifest(&m)?)?;
        let script=base.join("peer.py");
        let peer=crate::study_scheduler::COORDINATOR_TEST_PEER.replace("'Verify analysis',[serial['task_id']]","'Verify analysis',[]").replace("'Synthesize report',[verify['task_id'],review['task_id']]","'Synthesize report',[review['task_id']]").replace("'candidate_id':c['candidate_id']}","'candidate_id':c['candidate_id'],'intent':'resident_verifier' if role=='verifier' else 'one_shot'}");
        ensure!(peer!=crate::study_scheduler::COORDINATOR_TEST_PEER&&!peer.contains("'Synthesize report',[verify['task_id'],review['task_id']]"),"Standalone resident fixture was not configured");
        let peer=peer.replace("'text':sys.argv[1]","'text':(json.dumps({'claim_id':json.loads(p['prompt'][-1]['text'].splitlines()[-1])['claim_id'],'grade':'supported','reason':'Exact excerpt states measurement.'}) if 'Assess only the following claim' in p['prompt'][-1]['text'] else sys.argv[1])");
        std::fs::write(&script,peer)?;
        let device=PathBuf::from(std::env::var_os("XDG_CONFIG_HOME").context("Isolated device root required")?);
        ensure!(device.is_absolute()&&device.file_name().and_then(|x|x.to_str()).is_some_and(|x|x.starts_with("litshop-resident-fixture-")),"Fresh isolated device root required");
        let config=default_registry_path()?;ensure!(config.starts_with(&device)&&!config.exists(),"Never use an existing owner registry");
        let mut registry=AgentRegistry::load(&config)?;let python=PathBuf::from("/usr/bin/python3").canonicalize()?;
        let mut main=AgentProfile::new("Fixture Coordinator".into(),python.clone())?;main.args=vec![script.to_str().unwrap().into()];
        main.research_access=ResearchAccess::ReadWrite;main.research_transport=ResearchTransport::Native;
        main.research_tools=Some(BTreeSet::from([litshop_plugins::todo_wire::DELEGATE.into()]));main.timeout_seconds=15;
        registry.insert(main.clone())?;p=project.declare_agent(p.generation,StudyAgentRole::Coordinator,"Coordinator",&main.id,&main.name)?;
        let mut verifier=None;
        for role in [StudyAgentRole::Executor,StudyAgentRole::Verifier,StudyAgentRole::Reviewer,StudyAgentRole::Writer]{
            let mut profile=AgentProfile::new(format!("Fixture {role:?}"),python.clone())?;profile.args=vec![script.to_str().unwrap().into(),"Fixture local bibliography response".into()];
            profile.research_access=ResearchAccess::Off;profile.research_transport=ResearchTransport::Native;profile.timeout_seconds=15;registry.insert(profile.clone())?;
            p=project.declare_agent(p.generation,role,&format!("{role:?}"),&profile.id,&profile.name)?;
            if role==StudyAgentRole::Verifier{verifier=Some(profile)}
        }
        let verifier=verifier.unwrap();registry.save(&config)?;
        let root=project.root().join("schedule");std::fs::create_dir(&root)?;
        let mut runner=StudyRunner::new(StudyStore::create(&root,"Native resident","")?,2)?;
        let cb=p.agent_bindings.iter().find(|b|b.role==StudyAgentRole::Coordinator).unwrap();
        let review=runner.prepare_native_coordinator(&project,&cb.id,MainWorkflowSelection{metadata:true,checklist:true,delegate:true,result_proposal:false})?;
        runner.start_native_coordinator(review,true)?;
        let deadline=Instant::now()+Duration::from_secs(45);
        let view=loop{runner.poll()?;if let Some(v)=runner.native_coordinator_status()?.filter(|v|v.can_send()){break v}ensure!(Instant::now()<deadline,"Coordinator not ready");thread::sleep(Duration::from_millis(5));};
        let turn=runner.native_coordinator_control(view,NativeMainAction::Send("Organize research".into()),true)?.context("No actual Coordinator turn")?;
        loop{runner.poll()?;if runner.native_coordinator_status()?.is_some_and(|v|v.can_send()&&v.completed_turn==Some(turn)){break}ensure!(Instant::now()<deadline,"No reviewed delegation");thread::sleep(Duration::from_millis(5));}
        let choices=runner.native_resident_choices(&project)?;assert_eq!(choices.len(),1);
        let c=choices[0].clone();assert!(!c.renewal_required&&!c.can_renew);let reference=p.references[0].id.clone();let refs=vec![reference.clone()];
        let review=runner.prepare_native_resident_launch(&project,&c.task_id,c.task_revision,refs.clone(),false)?;assert_eq!(review.references().len(),1);assert!(review.references()[0].manifest_sha256.is_some());
        assert!(runner.start_native_resident_launch(review,false).is_err());assert!(runner.native_resident_owner_view(&project)?.is_none());assert_eq!(runner.active_count(),0);
        let review=runner.prepare_native_resident_launch(&project,&c.task_id,c.task_revision,refs.clone(),false)?;
        let digest=review.association_revision().to_owned();let run=runner.start_native_resident_launch(review,true)?;
        let pending=loop{runner.poll()?;if let Some(v)=runner.native_resident_owner_view(&project)?.filter(|v|v.phase==NativeResidentOwnerPhase::NeedsSourceReview){break v}ensure!(Instant::now()<deadline,"Actual automatic Ready to owner pump failed");thread::sleep(Duration::from_millis(5));};
        let actor=pending.actor.clone().context("No observed resident actor")?;let idkey=research_validation_key(library.root(),&id,m.revision)?;
        assert_eq!(actor.task_id,c.task_id);assert_eq!(actor.attempt_id,run);assert_eq!(pending.association_revision.as_deref(),Some(digest.as_str()));assert!(!pending.local_only&&pending.provider.is_none());
        assert_eq!(runner.state().sessions.status(&run).unwrap().started_turn_count,Some(0));
        let source=runner.prepare_native_resident_doi_review(IdentifierProvider::Crossref)?;assert_eq!(source.actor(),&actor);assert_eq!(source.reviewed_dois().count(),0);
        assert!(runner.approve_native_resident_doi_review(source,false).is_err());assert!(runner.enable_native_resident_local_only(false).is_err());
        runner.enable_native_resident_local_only(true)?;
        loop{runner.poll()?;if research_validation_status(library.root(),&p.id,&idkey)?.is_some_and(|s|s.state==ValidationState::Unverifiable){break}ensure!(Instant::now()<deadline,"Local-only bibliography did not complete");thread::sleep(Duration::from_millis(5));}
        let state=runner.native_resident_owner_view(&project)?.unwrap();assert!(state.local_only&&state.provider.is_none());assert_eq!(state.actor.as_ref(),Some(&actor));
        let selection=ClaimSource::Plaintext{selection:AgentSourceSelection{unit_id:id,revision:m.revision,locator:AgentSourceLocator::AttachmentUtf8{attachment_id:a.id,version:a.version,sha256:a.sha256},offset:0,length:quote.len() as u32}};
        let review=runner.prepare_native_claim_review(&reference,selection.clone(),quote,"Measurement reported was 42.".into(),None)?;
        let claim=runner.enqueue_native_claim_review(review,true)?;
        loop{runner.poll()?;if runner.native_claim_history(&project,0,16)?.iter().any(|r|r.request.id==claim&&r.grade()==ClaimGrade::Supported){break}ensure!(Instant::now()<deadline,"Claim not assessed");thread::sleep(Duration::from_millis(5));}
        assert_eq!(runner.state().sessions.status(&run).unwrap().started_turn_count,Some(2));assert_eq!(runner.snapshot()?.tasks.len(),5);
        let mut stopped_claims=vec![];
        for text in ["Queued claim A, no provider call","Queued claim B, no provider call"]{
            let review=runner.prepare_native_claim_review(&reference,selection.clone(),quote,text.into(),None)?;
            stopped_claims.push(runner.enqueue_native_claim_review(review,true)?);
        }
        // No scheduler tick has selected either claim. Exact owner stop must
        // retire BOTH approvals, not just whichever claim_lane is occupied.
        assert_eq!(runner.state().sessions.status(&run).unwrap().started_turn_count,Some(2));
        let stop=runner.native_resident_owner_view(&project)?.unwrap();assert!(runner.stop_native_resident_exact(&project,&stop,false).is_err());runner.stop_native_resident_exact(&project,&stop,true)?;
        while runner.active_count()>0{runner.poll()?;ensure!(Instant::now()<deadline,"Resident not reaped");thread::sleep(Duration::from_millis(5));}
        let rows=runner.native_claim_history(&project,0,16)?;
        for id in stopped_claims{
            let row=rows.iter().find(|r|r.request.id==id).context("Queued claim retirement missing")?;
            assert!(matches!(row.state,crate::claim_assessment::ClaimAssessmentState::Unassessed{reason:crate::claim_assessment::ClaimUnavailable::OwnerCancelled}));
            assert!(row.admitted_actor.is_none()&&row.admitted_prompt_sha256.is_none());
        }
        let renew=runner.prepare_native_resident_renewal(&project,refs.clone())?;assert_eq!(renew.task().task_id,c.task_id);assert!(runner.approve_native_resident_renewal(renew,false).is_err());
        let renew=runner.prepare_native_resident_renewal(&project,refs.clone())?;let same=runner.approve_native_resident_renewal(renew,true)?;assert_eq!(same,c.task_id);
        let b=p.agent_bindings.iter().find(|b|b.role==StudyAgentRole::Verifier).unwrap();
        let ordinary=runner.review(&same,verifier.review()?)?.with_agent_role(project.clone(),b.clone(),config.clone())?;assert!(runner.approve(ordinary,true).is_err());assert_eq!(runner.active_count(),0);
        let candidate=runner.native_resident_choices(&project)?.into_iter().find(|t|t.task_id==same).context("Renewed candidate missing")?;
        let review=runner.prepare_native_resident_launch(&project,&same,candidate.task_revision,refs,false)?;
        let run2=runner.start_native_resident_launch(review,true)?;
        let restored=loop{runner.poll()?;if let Some(v)=runner.native_resident_owner_view(&project)?.filter(|v|v.phase==NativeResidentOwnerPhase::Idle&&v.actor.is_some()){break v}ensure!(Instant::now()<deadline,"Renewed same actor not ready");thread::sleep(Duration::from_millis(5));};
        assert_ne!(run2,run);assert_ne!(restored.actor.as_ref().unwrap().session_epoch,actor.session_epoch);assert!(!restored.local_only&&restored.provider.is_none());assert_eq!(runner.state().sessions.status(&run2).unwrap().started_turn_count,Some(0));
        runner.stop_native_resident_exact(&project,&restored,true)?;
        while runner.active_count()>0{runner.poll()?;ensure!(Instant::now()<deadline,"Renewed verifier not reaped");thread::sleep(Duration::from_millis(5));}
        let v=runner.native_coordinator_status()?.context("Coordinator unavailable")?;runner.native_coordinator_control(v,NativeMainAction::Close,true)?;
        while runner.native_owner_live(){runner.poll()?;ensure!(Instant::now()<deadline,"Coordinator not reaped");thread::sleep(Duration::from_millis(5));}
        Ok(())
    }
}
