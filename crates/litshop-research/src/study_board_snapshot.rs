//! Owner-only research board projection. This reads the existing canonical
//! scheduler journal; it never acquires the scheduler writer, recovers a
//! process, creates a task, or makes a historical receipt a launch grant.
use super::*;
use crate::study_project::StudyAgentRole;

/// The origin of a real, append-only delegation, not an organizational
/// parent, dependency, current role selection, graph pin, or replacement.
#[derive(Clone,Debug,PartialEq,Eq)]
pub enum BoardDelegationOrigin {
    Coordinator { conversation_id:String, session_epoch:String, project_generation:u64 },
    LegacyTask { task_id:String, attempt_id:String, project_generation:u64 },
}
#[derive(Clone,Debug,PartialEq,Eq)]
pub struct BoardDelegation {
    pub child_task_id:String,
    pub event_sequence:u64,
    pub origin:BoardDelegationOrigin,
    /// Only an original typed reservation says it is a resident intent.
    /// The separate board resident_task_id includes verified legacy bindings.
    pub intent:DelegationIntent,
}
/// Additional replay-derived origin for the pre-main-Coordinator format. No
/// new serialized Action, table, public wire field, or history rewrite.
#[derive(Clone,Debug,PartialEq,Eq)]
pub(super) struct LegacyBoardDelegation {
    pub parent_task_id:String,
    pub parent_attempt_id:String,
    pub event_sequence:u64,
    pub project_id:String,
    pub project_generation:u64,
}
#[derive(Clone,Debug,PartialEq,Eq)]
pub struct BoardCoordinatorText {
    pub value:String,
    pub event_sequence:u64,
    pub origin_session_epoch:String,
    pub origin_project_generation:u64,
}
/// Host-local card metadata. RecordedActive is a historical journal state,
/// not a live process claim. A UI overlays current runtime status only when
/// the same project, conversation and recorded epoch are still observed.
#[derive(Clone,Debug,PartialEq,Eq)]
pub struct BoardCoordinator {
    pub conversation_id:String,
    pub revision:u64,
    pub recorded_phase:CoordinatorPhase,
    pub recorded_project_generation:u64,
    pub recorded_session_epoch:Option<String>,
    pub title:Option<BoardCoordinatorText>,
    pub summary:Option<BoardCoordinatorText>,
    pub checklist:Vec<CoordinatorTodo>,
    pub updated_ms:u64,
}
/// One committed scheduler head, one actual coordinator node (or none),
/// actual delegation edges and the unchanged ordinary task DAG/dashboard.
/// Local owner data, intentionally not serialized into the WebView protocol.
#[derive(Clone,Debug,PartialEq,Eq)]
pub struct StudyBoardSnapshot {
    pub project_id:String,
    pub project_generation:u64,
    pub schedule_revision:u64,
    pub dashboard:StudyDashboard,
    pub coordinator:Option<BoardCoordinator>,
    pub delegations:Vec<BoardDelegation>,
    pub resident_task_id:Option<String>,
}
fn generation_current(project:&ProjectSnapshot,id:&str,generation:u64)->bool{
    project.id==id&&generation>0&&generation<=project.generation
}
fn actor_current(project:&ProjectSnapshot,conversation:&str,actor:&CoordinatorActor)->bool{
    generation_current(project,&actor.project_id,actor.project_generation)
        &&actor.conversation_id==conversation&&valid_id(&actor.session_epoch)
        &&actor.agent.role.as_ref().is_some_and(|r|r.project_id==actor.project_id
            &&r.project_generation==actor.project_generation&&r.role==StudyAgentRole::Coordinator)
}
fn board_text(project:&ProjectSnapshot,conversation:&str,head:u64,text:&CoordinatorText)->Result<BoardCoordinatorText>{
    ensure!(text.sequence>0&&text.sequence<=head&&actor_current(project,conversation,&text.source.actor),
        "Coordinator board text provenance differs");
    Ok(BoardCoordinatorText{value:text.value.clone(),event_sequence:text.sequence,
        origin_session_epoch:text.source.actor.session_epoch.clone(),origin_project_generation:text.source.actor.project_generation})
}
impl Projection{
    fn board_snapshot(&self,project:&ProjectSnapshot,head:&Head)->Result<StudyBoardSnapshot>{
        ensure!(valid_id(&project.id)&&project.generation>0&&head.seq==self.revision,"Research board scope differs");
        let dashboard=self.dashboard();
        let mut delegations=Vec::new();
        for (child,record) in &self.tasks{
            let Some(origin)=&record.legacy_board_delegation else{continue};
            ensure!(origin.event_sequence>0&&origin.event_sequence<=head.seq
                &&child!=&origin.parent_task_id&&self.tasks.contains_key(&origin.parent_task_id)
                &&self.runs.contains(&origin.parent_attempt_id)
                &&generation_current(project,&origin.project_id,origin.project_generation),"Legacy board delegation provenance differs");
            delegations.push(BoardDelegation{child_task_id:child.clone(),event_sequence:origin.event_sequence,
                origin:BoardDelegationOrigin::LegacyTask{task_id:origin.parent_task_id.clone(),attempt_id:origin.parent_attempt_id.clone(),
                    project_generation:origin.project_generation},intent:DelegationIntent::OneShot});
        }
        let mut resident_task_id=None;
        let coordinator=if let Some(main)=&self.coordinator.main{
            let role=main.agent.role.as_ref().context("Coordinator board role unavailable")?;
            ensure!(generation_current(project,&main.project_id,role.project_generation)&&role.project_id==main.project_id
                &&role.role==StudyAgentRole::Coordinator&&valid_id(&main.conversation_id)
                &&!self.tasks.contains_key(&main.conversation_id)&&main.revision>0&&main.revision<=head.seq,
                "Coordinator board scope differs");
            if let Some(actor)=&main.actor{
                ensure!(actor_current(project,&main.conversation_id,actor)&&actor.agent==main.agent,"Coordinator board actor differs");
            }
            for (child,d) in &main.delegations{
                ensure!(child==&d.task_id&&self.tasks.contains_key(child)
                    &&d.sequence>0&&d.sequence<=main.revision
                    &&actor_current(project,&main.conversation_id,&d.origin.actor)
                    &&d.target_role.project_id==project.id&&d.target_role.project_generation==d.origin.actor.project_generation
                    &&d.target_role.role.is_delegatable(),"Coordinator board delegation provenance differs");
                delegations.push(BoardDelegation{child_task_id:child.clone(),event_sequence:d.sequence,
                    origin:BoardDelegationOrigin::Coordinator{conversation_id:main.conversation_id.clone(),
                        session_epoch:d.origin.actor.session_epoch.clone(),project_generation:d.origin.actor.project_generation},intent:d.intent});
            }
            if let Some(task)=main.resident_task_id(){
                ensure!(self.tasks.contains_key(task),"Coordinator board resident is missing");
                resident_task_id=Some(task.to_owned());
            }
            let mut checklist=main.checklist.values().cloned().collect::<Vec<_>>();
            checklist.sort_by_key(|t|(t.created_ms,t.id.clone()));
            Some(BoardCoordinator{conversation_id:main.conversation_id.clone(),revision:main.revision,recorded_phase:main.phase,
                recorded_project_generation:role.project_generation,recorded_session_epoch:main.actor.as_ref().map(|a|a.session_epoch.clone()),
                title:main.title.as_ref().map(|t|board_text(project,&main.conversation_id,main.revision,t)).transpose()?,
                summary:main.summary.as_ref().map(|t|board_text(project,&main.conversation_id,main.revision,t)).transpose()?,
                checklist,updated_ms:main.updated_ms})
        }else{None};
        // The canonical creation events are distinct; never select one
        // plausible origin if a future invalid/ambiguous projection appears.
        let mut seen=BTreeSet::new();
        ensure!(delegations.len()<=dashboard.schedule.tasks.len()&&delegations.iter().all(|d|seen.insert(d.child_task_id.clone())),
            "Ambiguous board delegation");
        delegations.sort_by_key(|d|d.event_sequence);
        Ok(StudyBoardSnapshot{project_id:project.id.clone(),project_generation:project.generation,schedule_revision:head.seq,
            dashboard,coordinator,delegations,resident_task_id})
    }
}
impl StudyStore{
    /// Existing exclusive owner path. No additional replay and no new writer.
    /// The full project snapshot and held schedule identity are checked at
    /// this single observation boundary; call outside the UI paint callback.
    pub fn board_snapshot(&self,project:&StudyProject,expected:&ProjectSnapshot)->Result<StudyBoardSnapshot>{
        ensure!(self.root==project.root().join("schedule"),"Research board schedule belongs to another project");
        project.try_with_reviewed_snapshot(expected,||{
            self.healthy()?;
            self.state.board_snapshot(expected,&self.head)
        })
    }
}
/// Closed/inactive board path. An absent schedule is distinct from a corrupt
/// or inaccessible one. A single canonical snapshot is replayed inside the
/// existing read-only SQLite transaction, under a reviewed project scope.
/// A newer scheduler commit after this observation requires a new snapshot;
/// this DTO is not a permission or mutation precondition by itself.
pub fn read_study_board(project:&StudyProject,expected:&ProjectSnapshot)->Result<Option<StudyBoardSnapshot>>{
    project.try_with_reviewed_snapshot(expected,||{
        let control=project.root().join("schedule");
        match fs::symlink_metadata(&control){
            Err(e) if e.kind()==std::io::ErrorKind::NotFound=>Ok(None),
            Err(e)=>Err(e.into()),
            Ok(_)=>{
                let view=StudyScheduleBinding::open(&control)?.read(None)?;
                Ok(Some(view.state.board_snapshot(expected,&view.head)?))
            },
        }
    })
}

#[cfg(test)]
mod tests{
    use super::*;
    use litshop_core::Library;

    fn spec(title:&str,dependencies:Vec<String>,parent_id:Option<String>)->TaskSpec{
        TaskSpec{title:title.into(),prompt:"Fixture".into(),dependencies,parent_id,prompt_config:None}
    }
    fn receipt(project:&ProjectSnapshot,role:StudyAgentRole)->AttemptAgentReceipt{
        let b=project.agent_bindings.iter().find(|b|b.role==role).unwrap();
        AttemptAgentReceipt{prompt_graph:None,profile_id:b.profile_id.clone(),profile_revision:1,profile_name:format!("{role:?} fixture"),
            executable_sha256:"a".repeat(64),prompt_sha256:"b".repeat(64),
            role:Some(AttemptRoleReceipt{project_id:project.id.clone(),project_generation:project.generation,
                binding_id:b.id.clone(),binding_revision:b.revision,role,name:b.name.clone()})}
    }
    fn revision(s:&StudyStore,id:&str)->Result<u64>{
        Ok(s.snapshot()?.tasks.iter().find(|t|t.id==id).context("Fixture task unavailable")?.revision)
    }
    fn reserve_main(s:&mut StudyStore,project:&ProjectSnapshot,chat:&str,expected:Option<u64>,agent:&AttemptAgentReceipt)->Result<CoordinatorActor>{
        s.append(vec![Action::Coordinator{operation:coordinator::CoordinatorEvent::Reserve{
            project:project.id.clone(),conversation:chat.into(),expected,agent:agent.clone(),auxiliary_fingerprint:None}}])?;
        let actor=CoordinatorActor{project_id:project.id.clone(),project_generation:project.generation,conversation_id:chat.into(),
            session_epoch:new_id(),agent:agent.clone()};
        let expected=s.coordinator_progress()?.context("Fixture main missing")?.revision;
        s.append(vec![Action::Coordinator{operation:coordinator::CoordinatorEvent::Activate{expected,actor:actor.clone()}}])?;
        Ok(actor)
    }
    fn source(actor:&CoordinatorActor)->CoordinatorControl{
        CoordinatorControl{actor:actor.clone(),turn:1,request_id:new_id(),native:Some(CoordinatorNativeReceipt{
            logical_id:new_id(),permit_sequence:1,call_sha256:"c".repeat(64)}),xml:None}
    }
    fn delegate(s:&mut StudyStore,actor:&CoordinatorActor,target:&AttemptAgentReceipt,spec:TaskSpec,intent:DelegationIntent)->Result<String>{
        let id=new_id();let role=target.role.clone().context("Fixture target missing")?;
        let expected=s.coordinator_progress()?.context("Fixture main missing")?.revision;
        s.append(vec![Action::Coordinator{operation:coordinator::CoordinatorEvent::Delegate{expected,source:source(actor),id:id.clone(),
            spec,agent:TaskAgentChoice{profile_id:target.profile_id.clone(),profile_revision:target.profile_revision,
                binding:Some((role.binding_id.clone(),role.binding_revision))},target_role:role,intent}}])?;
        Ok(id)
    }
    /// Canonical SQLite fixture for both historical journal formats. The
    /// synthetic receipts here attest only persisted projection semantics;
    /// the actual native Coordinator worker is tested by StudyRunner's
    /// isolated ACP group fixture using this same board_snapshot entry point.
    #[test]
    fn board_snapshot_keeps_exact_main_and_legacy_provenance_without_recovery()->Result<()>{
        let temp=tempfile::tempdir()?;
        let library=temp.path().join("library");drop(Library::open(&library)?);
        let project=StudyProject::create(&temp.path().join("projects"),&library,"Board fixture","Exact relations")?;
        let mut p=project.snapshot()?;
        assert!(read_study_board(&project,&p)?.is_none());
        for role in [StudyAgentRole::Coordinator,StudyAgentRole::Executor,StudyAgentRole::Verifier]{
            p=project.declare_agent(p.generation,role,&format!("{role:?}"),&new_id(),&format!("{role:?} fixture"))?;
        }
        let root=project.root().join("schedule");fs::create_dir(&root)?;
        let mut s=StudyStore::create(&root,"Board fixture","Exact")?;
        let lead=receipt(&p,StudyAgentRole::Coordinator);
        let executor=receipt(&p,StudyAgentRole::Executor);
        let verifier=receipt(&p,StudyAgentRole::Verifier);
        let parent=s.add_task(spec("Historical lead",vec![],None))?;
        let other=s.add_task(spec("Ordinary root",vec![],None))?;
        let ordinary=s.add_task(spec("Owner authored child",vec![parent.clone()],Some(parent.clone())))?;
        let r=revision(&s,&parent)?;
        let claim=s.claim_ready(1,&BTreeMap::from([(parent.clone(),r)]))?.remove(0);
        s.mark_running_with_agent(&parent,&claim.run_id,Some(lead.clone()))?;
        let legacy=new_id();let target=executor.role.as_ref().unwrap();
        s.append(vec![Action::Delegate{id:legacy.clone(),spec:spec("Historical delegation",vec![parent.clone()],Some(parent.clone())),
            agent:TaskAgentChoice{profile_id:executor.profile_id.clone(),profile_revision:1,
                binding:Some((target.binding_id.clone(),target.binding_revision))},parent_run:claim.run_id.clone()}])?;
        let legacy_sequence=revision(&s,&legacy)?;
        let recorded=s.board_snapshot(&project,&p)?;
        let from_disk=read_study_board(&project,&p)?.context("Board absent")?;
        assert_eq!(recorded,from_disk);assert!(recorded.coordinator.is_none());
        assert_eq!(recorded.delegations,vec![BoardDelegation{child_task_id:legacy.clone(),event_sequence:legacy_sequence,
            origin:BoardDelegationOrigin::LegacyTask{task_id:parent.clone(),attempt_id:claim.run_id.clone(),project_generation:p.generation},
            intent:DelegationIntent::OneShot}]);
        assert_eq!(recorded.dashboard.schedule.tasks.iter().find(|t|t.id==parent).unwrap().status,TaskStatus::Running);
        assert!(recorded.dashboard.schedule.tasks.iter().find(|t|t.id==legacy).unwrap().active_run.is_none());
        // Same live writer still owns the schedule; read-only board never
        // interrupts its running task or appends a recovery event.
        assert_eq!(s.snapshot()?,recorded.dashboard.schedule);
        s.finish(&parent,&claim.run_id,TaskStatus::Succeeded,"Fixture completed")?;
        let r=revision(&s,&legacy)?;
        s.edit_task(&legacy,r,spec("Reparented",vec![parent.clone()],Some(other.clone())))?;
        // Recorded origin stays at creation even when the owner changes
        // ordinary hierarchy and task revision.
        let old=s.board_snapshot(&project,&p)?;
        assert_eq!(old.delegations,recorded.delegations);
        assert_eq!(old.dashboard.schedule.tasks.iter().find(|t|t.id==legacy).unwrap().parent_id.as_deref(),Some(other.as_str()));
        let chat=new_id();
        let actor=reserve_main(&mut s,&p,&chat,None,&lead)?;
        let expected=s.coordinator_progress()?.unwrap().revision;
        s.append(vec![Action::Coordinator{operation:coordinator::CoordinatorEvent::Title{expected,source:source(&actor),value:"Research".into()}}])?;
        let expected=s.coordinator_progress()?.unwrap().revision;
        s.append(vec![Action::Coordinator{operation:coordinator::CoordinatorEvent::Summary{expected,source:source(&actor),value:"Recorded progress".into()}}])?;
        let expected=s.coordinator_progress()?.unwrap().revision;
        let todo=new_id();
        s.append(vec![Action::Coordinator{operation:coordinator::CoordinatorEvent::TodoAdd{expected,source:source(&actor),id:todo.clone(),title:"Review sources".into()}}])?;
        let child=delegate(&mut s,&actor,&executor,spec("Direct delegation",vec![legacy.clone()],None),DelegationIntent::OneShot)?;
        let child_sequence=revision(&s,&child)?;
        let resident=delegate(&mut s,&actor,&verifier,spec("Reserved verifier",vec![],None),DelegationIntent::ResidentVerifier)?;
        let resident_sequence=revision(&s,&resident)?;
        let board=s.board_snapshot(&project,&p)?;
        assert_eq!(read_study_board(&project,&p)?,Some(board.clone()));
        assert_eq!(board.dashboard,s.dashboard()?);
        assert_eq!(board.schedule_revision,board.dashboard.schedule.revision);
        assert_eq!(board.dashboard.schedule.tasks.len(),6);
        assert!(!board.dashboard.schedule.tasks.iter().any(|t|t.id==chat));
        assert_eq!(board.dashboard.todos.len(),0);
        assert_eq!(board.resident_task_id.as_deref(),Some(resident.as_str()));
        assert_eq!(board.delegations.len(),3);
        assert!(!board.delegations.iter().any(|d|d.child_task_id==ordinary||d.child_task_id==other));
        assert_eq!(board.delegations[0],old.delegations[0]);
        for (index,id,seq,intent) in [(1,&child,child_sequence,DelegationIntent::OneShot),(2,&resident,resident_sequence,DelegationIntent::ResidentVerifier)]{
            assert_eq!(board.delegations[index],BoardDelegation{child_task_id:id.clone(),event_sequence:seq,intent,
                origin:BoardDelegationOrigin::Coordinator{conversation_id:chat.clone(),session_epoch:actor.session_epoch.clone(),project_generation:p.generation}});
            let task=board.dashboard.schedule.tasks.iter().find(|t|&t.id==id).unwrap();
            assert_eq!(task.status,TaskStatus::Pending);assert!(task.active_run.is_none()&&task.parent_id.is_none());
        }
        let direct=board.dashboard.schedule.tasks.iter().find(|t|t.id==child).unwrap();
        assert_eq!(direct.dependencies,vec![legacy.clone()]);
        let main=board.coordinator.as_ref().unwrap();
        assert_eq!(main.conversation_id,chat);assert_eq!(main.recorded_phase,CoordinatorPhase::RecordedActive);
        assert_eq!(main.recorded_session_epoch.as_deref(),Some(actor.session_epoch.as_str()));
        assert_eq!(main.title.as_ref().unwrap().value,"Research");
        assert_eq!(main.summary.as_ref().unwrap().origin_session_epoch,actor.session_epoch);
        assert_eq!(main.checklist[0].id,todo);

        let expected=s.coordinator_progress()?.unwrap().revision;
        s.append(vec![Action::Coordinator{operation:coordinator::CoordinatorEvent::Close{expected}}])?;
        let expected=s.coordinator_progress()?.unwrap().revision;
        let second=reserve_main(&mut s,&p,&chat,Some(expected),&lead)?;
        let again=s.board_snapshot(&project,&p)?;
        assert_eq!(again.delegations,board.delegations);
        assert_eq!(again.coordinator.as_ref().unwrap().recorded_session_epoch.as_deref(),Some(second.session_epoch.as_str()));
        assert_eq!(again.coordinator.as_ref().unwrap().title,main.title);
        // Stale project generation and another project cannot read this
        // writer's board; the current generation still retains old origins.
        let foreign=StudyProject::create(&temp.path().join("projects"),&library,"Other","Different scope")?;
        assert!(s.board_snapshot(&foreign,&foreign.snapshot()?).is_err());
        let newer=project.update_metadata(p.generation,"Board renamed","Exact relations")?;
        assert!(s.board_snapshot(&project,&p).is_err());
        assert!(read_study_board(&project,&p).is_err());
        let after=s.board_snapshot(&project,&newer)?;
        assert_eq!(after.delegations,again.delegations);
        assert_eq!(after.project_generation,newer.generation);
        assert_eq!(read_study_board(&project,&newer)?,Some(after.clone()));
        // Reader did not recover the historical recorded-active main. Only
        // a genuinely new writer's normal open recovery changes that state.
        assert_eq!(s.coordinator_progress()?.unwrap().phase,CoordinatorPhase::RecordedActive);
        drop(s);
        let reopened=StudyStore::open(&root)?;
        let recovered=reopened.board_snapshot(&project,&newer)?;
        assert_eq!(recovered.coordinator.as_ref().unwrap().recorded_phase,CoordinatorPhase::Interrupted);
        assert_eq!(recovered.delegations,after.delegations);
        assert_eq!(read_study_board(&project,&newer)?,Some(recovered));
        Ok(())
    }
}
