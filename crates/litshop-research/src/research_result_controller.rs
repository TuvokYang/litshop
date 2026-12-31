//! UI/owner workflow for result archiving. All I/O methods are designed for
//! a background job on the application's existing Library writer, never a
//! competing writer. No agent handler/tool registration.
//!
//! GPUI integration contract: the owned dialog retains ArchiveLifetime and
//! ArchiveSelection; opening only discovers read-only project/workspace
//! metadata. Move the existing Workbench Library writer into start_job for
//! prepare, return ArchiveReview through a one-shot channel, and render its
//! exact view (including all reference identities, DOI/URL, path/size/hash).
//! Keep the review private; no JSON roundtrip or second library open. A
//! subsequent explicit confirm with exactly the displayed candidate/digest
//! uses the same writer handoff and returns the ordinary indexed selection.
//! Cancel/close revokes ArchiveLifetime; do not show success on a denied or
//! inspection-needed result. A library results view uses service::list_results
//! then select_result and plan_restore on an explicit owner selection; plans
//! never authorize file restoration or execution.
use anyhow::{ensure, Result};
use std::{path::{Path,PathBuf}, sync::{Arc,atomic::{AtomicBool,Ordering}}};
use litshop_core::Library;
use crate::{
    research_result::{ResultFileRole,MAX_RESULT_FILE_BYTES,MAX_RESULT_FILES},
    research_result_service::{ArchiveConfirmation,ArchiveCommitOutcome,ArchiveFileRequest,ArchiveRequest,ArchiveReviewView,PendingArchive,prepare_archive},
    study_project::{StudyProject,StudySnapshot},
    study_scheduler::{read_study_dashboard,StudyDashboard,StudyScheduleBinding,TaskStatus},
    study_workspace::{EntryKind,RelativePath,WorkspaceRights,WorkspaceList},
};

/// One modal lifetime. Drop/close cancels queued work and all guards. A
/// captured token is a fence, not an approval, and cannot be reset.
pub struct ArchiveLifetime(Arc<AtomicBool>);
#[derive(Clone)]
pub struct ArchiveGuard(Arc<AtomicBool>);
impl Default for ArchiveLifetime{
    fn default()->Self{Self(Arc::new(AtomicBool::new(true)))}
}
impl ArchiveLifetime{
    pub fn guard(&self)->ArchiveGuard{ArchiveGuard(self.0.clone())}
    pub fn cancel(&self){self.0.store(false,Ordering::Release)}
}
impl Drop for ArchiveLifetime{fn drop(&mut self){self.cancel();}}
impl ArchiveGuard{pub fn current(&self)->bool{self.0.load(Ordering::Acquire)}}

/// Modal-local discovery never recovers abandoned scheduler state.
#[derive(Clone,Debug,PartialEq,Eq)]
pub struct ArchiveProject{
    pub library_root:PathBuf,
    pub project_root:PathBuf,
    pub snapshot:StudySnapshot,
    pub workspace_path:PathBuf,
    pub dashboard:StudyDashboard,
}
fn ready(d:&StudyDashboard)->bool{
    let (tasks,total)=d.task_progress();
    let (todos,todo_total)=d.todo_progress(None);
    total>0&&tasks==total&&todos==todo_total&&d.schedule.tasks.iter().all(|t|t.active_run.is_none()&&
        (t.status==TaskStatus::Invalidated||t.status==TaskStatus::Succeeded&&t.result_usable&&t.blocked_by.is_empty()))
}
impl ArchiveProject{
    pub fn inspect(library:&Path,project:&Path,guard:&ArchiveGuard)->Result<Self>{
        ensure!(guard.current(),"Archive closed");
        let p=StudyProject::open(project,library)?;
        let snapshot=p.snapshot()?;
        let dashboard=read_study_dashboard(&p.root().join("schedule"))?;
        ensure!(guard.current()&&p.snapshot()?==snapshot,"Research changed during inspection");
        ensure!(ready(&dashboard),"Research and TODOs must be complete before archiving");
        Ok(Self{library_root:p.bound_library().to_owned(),project_root:p.root().to_owned(),
            workspace_path:p.workspace().to_owned(),snapshot,dashboard})
    }
    fn checked_project(&self,guard:&ArchiveGuard)->Result<StudyProject>{
        ensure!(guard.current(),"Archive closed");
        let p=StudyProject::open(&self.project_root,&self.library_root)?;
        ensure!(p.snapshot()?==self.snapshot&&read_study_dashboard(&p.root().join("schedule"))?==self.dashboard&&
            p.workspace()==self.workspace_path&&guard.current(),"Research changed; inspect again");
        Ok(p)
    }
    /// Explicit folder selection within the managed project. No OS-global
    /// path picker or recursive auto-read; paginate through reviewed metadata.
    pub fn list(&self,dir:Option<&str>,after:Option<&str>,owner_approved:bool,guard:&ArchiveGuard)->Result<WorkspaceList>{
        ensure!(owner_approved,"Explicit workspace browsing required");
        let p=self.checked_project(guard)?;
        let lease=p.review_workspace()?.approve(true,WorkspaceRights::READ_ONLY)?;
        let dir=dir.map(RelativePath::new).transpose()?;
        let after=after.map(RelativePath::new).transpose()?;
        let page=lease.list_after(dir.as_ref(),after.as_ref(),64)?;
        lease.check_current()?;
        self.checked_project(guard)?;
        Ok(page)
    }
    /// Owner-only candidates from the exact closed main Coordinator's
    /// verified journal. No pending proposal is executable authority.
    pub fn completed_proposals(&self,guard:&ArchiveGuard)->Result<Vec<crate::research_result_tools::ResultProposal>>{
        use crate::study_scheduler::{read_main_coordinator,CoordinatorPhase,TodoStatus};
        let p=self.checked_project(guard)?;
        let view=read_main_coordinator(&p,&self.snapshot)?;
        ensure!(view.schedule_revision==self.dashboard.schedule.revision&&guard.current(),"Research changed; inspect again");
        let Some(main)=view.main else{return Ok(vec![])};
        if main.phase!=CoordinatorPhase::Closed||!main.checklist.values().all(|t|matches!(t.status,TodoStatus::Done|TodoStatus::Invalidated)){return Ok(vec![]);}
        let mut proposals=main.result_proposals.into_values().filter(|proposal|
            main.actor.as_ref()==Some(&proposal.origin.actor)&&proposal.origin.actor.project_id==self.snapshot.id&&proposal.origin.actor.project_generation==self.snapshot.generation
        ).collect::<Vec<_>>();
        proposals.sort_by(|a,b|b.sequence.cmp(&a.sequence));
        self.checked_project(guard)?;
        Ok(proposals)
    }
    /// Consume no model proof as consent. The application's ordinary review
    /// modal receives exactly the staged candidate and the existing one-shot
    /// confirmation pathway. Never automatically retry this operation.
    pub fn prepare_proposal(&self,library:&Library,proposal:&crate::research_result_tools::ResultProposal,owner_approved:bool,guard:&ArchiveGuard,job_current:&dyn Fn()->bool)->Result<ArchiveReview>{
        ensure!(owner_approved&&guard.current()&&job_current()&&library.root()==self.library_root,"Archive proposal approval/scope unavailable");
        ensure!(self.completed_proposals(guard)?.iter().any(|p|p==proposal),"Selected proposal changed; inspect again");
        let p=self.checked_project(guard)?;
        let store=StudyScheduleBinding::open(&p.root().join("schedule"))?.open_idle_for_review()?;
        ensure!(store.dashboard()?==self.dashboard&&p.snapshot()?==self.snapshot&&store.coordinator_progress()?.and_then(|m|m.result_proposals.get(&proposal.id).cloned()).as_ref()==Some(proposal),"Research proposal changed; inspect again");
        let current=||guard.current()&&job_current();
        let pending=crate::research_result_tools::prepare_proposed_archive(library,&p,&store,&proposal.id,true,&current)?;
        ensure!(current()&&pending.view().preview.contents.project_id==self.snapshot.id&&
            pending.view().preview.contents.project_generation==self.snapshot.generation&&
            pending.view().preview.contents.schedule_revision==self.dashboard.schedule.revision,"Archive scope changed");
        Ok(ArchiveReview{project:self.clone(),pending,guard:guard.clone()})
    }
    /// Stage exact explicit file selections using current, exclusive idle
    /// scheduler authority. No open() recovery, claim, or task execution.
    pub fn prepare(&self,library:&Library,request:ArchiveRequest,owner_approved:bool,guard:&ArchiveGuard,job_current:&dyn Fn()->bool)->Result<ArchiveReview>{
        ensure!(owner_approved&&guard.current()&&job_current()&&library.root()==self.library_root,"Archive approval/scope unavailable");
        let p=self.checked_project(guard)?;
        let store=StudyScheduleBinding::open(&p.root().join("schedule"))?.open_idle_for_review()?;
        ensure!(store.dashboard()?==self.dashboard&&p.snapshot()?==self.snapshot,"Research changed; inspect again");
        let current=||guard.current()&&job_current();
        let pending=prepare_archive(library,&p,&store,request,true,&current)?;
        ensure!(current()&&pending.view().preview.contents.project_id==self.snapshot.id&&
            pending.view().preview.contents.project_generation==self.snapshot.generation&&
            pending.view().preview.contents.schedule_revision==self.dashboard.schedule.revision,"Archive scope changed");
        Ok(ArchiveReview{project:self.clone(),pending,guard:guard.clone()})
    }
}
/// Presentation-side selection model. Only concrete listed files may be
/// selected; the archive core still reopens every file and hashes its bytes.
#[derive(Default)]
pub struct ArchiveSelection{selected:Vec<ArchiveFileRequest>}
impl ArchiveSelection{
    pub fn files(&self)->&[ArchiveFileRequest]{&self.selected}
    pub fn remove(&mut self,path:&str){self.selected.retain(|f|f.path!=path)}
    pub fn select(&mut self,from:&WorkspaceList,path:&str,role:ResultFileRole)->Result<()>{
        ensure!(from.entries.iter().any(|e|e.path==path&&e.kind==EntryKind::File&&e.size.is_some_and(|n|n>0&&n<=MAX_RESULT_FILE_BYTES as u64)),"Select an eligible listed file");
        RelativePath::new(path)?;
        ensure!(self.selected.iter().any(|f|f.path==path)||self.selected.len()<MAX_RESULT_FILES,"Too many selected files");
        if role==ResultFileRole::FinalReport{
            // A new report replaces only the role on the former selection.
            // It remains explicitly selected evidence, not silently deleted.
            for f in &mut self.selected{if f.role==ResultFileRole::FinalReport{f.role=ResultFileRole::Evidence}}
        }
        self.remove(path);
        self.selected.push(ArchiveFileRequest{path:path.into(),role});
        Ok(())
    }
    pub fn request(&self,title:&str)->Result<ArchiveRequest>{
        ensure!(!title.trim().is_empty()&&self.selected.iter().filter(|f|f.role==ResultFileRole::FinalReport).count()==1,"Title and exactly one final report required");
        Ok(ArchiveRequest{title:title.trim().into(),selected:self.selected.clone(),remote_snapshot:None})
    }
}
/// Opaque reviewed candidate, tied to the same dialog generation. May cross
/// a worker channel; no writer or scheduler is held between review and confirm.
pub struct ArchiveReview{project:ArchiveProject,pending:PendingArchive,guard:ArchiveGuard}
impl ArchiveReview{
    pub fn view(&self)->&ArchiveReviewView{self.pending.view()}
    pub fn preview_file(&self,path:&str,approved:bool,job_current:&dyn Fn()->bool)->Result<Vec<u8>>{
        self.project.checked_project(&self.guard)?;
        let data=self.pending.read_selected_file(path,approved,&||self.guard.current()&&job_current())?;
        self.project.checked_project(&self.guard)?;
        Ok(data)
    }
    pub fn confirm(self,library:&mut Library,confirmation:ArchiveConfirmation,job_current:&dyn Fn()->bool)->Result<ArchiveCommitOutcome>{
        if !confirmation.approved||!self.guard.current()||!job_current(){return Ok(self.pending.cancel());}
        ensure!(library.root()==self.project.library_root,"Library changed; inspect again");
        let p=self.project.checked_project(&self.guard)?;
        let store=StudyScheduleBinding::open(&p.root().join("schedule"))?.open_idle_for_review()?;
        ensure!(store.dashboard()?==self.project.dashboard&&p.snapshot()?==self.project.snapshot,"Research changed; inspect again");
        self.pending.confirm(library,&p,&store,confirmation,&||self.guard.current()&&job_current())
    }
}
#[cfg(all(test,target_os="linux"))]
mod controller_tests{
    use super::*;
    use crate::study_scheduler::{StudyStore,TaskSpec,TodoStatus};
    use std::{collections::BTreeMap,fs};
    #[test]
    fn controller_is_send_and_lifetime_is_one_way(){
        fn assert_send<T:Send>(){}
        assert_send::<ArchiveProject>();assert_send::<ArchiveReview>();assert_send::<ArchiveGuard>();
        let life=ArchiveLifetime::default();let g=life.guard();assert!(g.current());drop(life);assert!(!g.current());
    }
    #[test]
    #[ignore="requires supported local filesystem"]
    fn no_implicit_recovery_when_abandoned_attempt_remains()->Result<()>{
        let root=std::env::var_os("LITSHOP_TEST_ARCHIVE_EXT_ROOT").expect("test-only filesystem");
        let dir=tempfile::tempdir_in(root)?;
        let lib=Library::open(dir.path().join("library"))?;
        let p=StudyProject::create(&dir.path().join("projects"),lib.root(),"Running research","")?;
        fs::create_dir(p.root().join("schedule"))?;
        let mut store=StudyStore::create(&p.root().join("schedule"),"Fixture","Research")?;
        let task=store.add_task(TaskSpec{prompt_config:None, title:"Task".into(),prompt:"Reproduce".into(),dependencies:vec![],parent_id:None})?;
        let rev=store.snapshot()?.tasks[0].revision;
        let run=store.claim_ready(1,&BTreeMap::from([(task.clone(),rev)]))?.remove(0).run_id;
        store.mark_running(&task,&run)?;
        let before=store.dashboard()?;
        drop(store);
        let life=ArchiveLifetime::default();
        assert!(ArchiveProject::inspect(lib.root(),p.root(),&life.guard()).is_err());
        assert!(StudyScheduleBinding::open(&p.root().join("schedule"))?.open_idle_for_review().is_err());
        assert_eq!(read_study_dashboard(&p.root().join("schedule"))?,before);
        Ok(())
    }
    #[test]
    #[ignore="requires supported local filesystem"]
    fn explicit_selection_and_job_review_publish_or_cancel()->Result<()>{
        let root=std::env::var_os("LITSHOP_TEST_ARCHIVE_EXT_ROOT").expect("test-only filesystem");
        let dir=tempfile::tempdir_in(root)?;
        let mut lib=Library::open(dir.path().join("library"))?;
        let p=StudyProject::create(&dir.path().join("projects"),lib.root(),"Completed research","")?;
        fs::create_dir(p.root().join("schedule"))?;
        let mut store=StudyStore::create(&p.root().join("schedule"),"Fixture","Research")?;
        let task=store.add_task(TaskSpec{prompt_config:None, title:"Task".into(),prompt:"Reproduce".into(),dependencies:vec![],parent_id:None})?;
        let life=ArchiveLifetime::default();let guard=life.guard();
        assert!(ArchiveProject::inspect(lib.root(),p.root(),&guard).is_err());
        // A vanished/stale GUI must not cause scheduler recovery.
        let before=store.snapshot()?;
        drop(store);
        assert!(ArchiveProject::inspect(lib.root(),p.root(),&guard).is_err());
        let binding=StudyScheduleBinding::open(&p.root().join("schedule"))?;
        let mut store=binding.open_idle_for_review()?;
        assert_eq!(before,store.snapshot()?);
        // Test setup completes exactly one durable task and checklist item.
        let snap=store.snapshot()?;let t=snap.tasks.iter().find(|t|t.id==task).unwrap();
        let todo=store.add_todo(snap.revision,&task,t.revision,None,"Evidence",&||true)?;
        let run=store.claim_ready(1,&std::collections::BTreeMap::from([(task.clone(),t.revision)]))?.remove(0).run_id;
        store.mark_running(&task,&run)?;
        let d=store.dashboard()?;let rev=d.schedule.tasks[0].revision;
        store.set_todo_status(d.schedule.revision,&task,rev,Some(run.clone()),&todo,d.todos[0].revision,TodoStatus::Running,"Started",&||true)?;
        let d=store.dashboard()?;
        store.set_todo_status(d.schedule.revision,&task,rev,Some(run.clone()),&todo,d.todos[0].revision,TodoStatus::Done,"Verified",&||true)?;
        store.finish(&task,&run,TaskStatus::Succeeded,"Actual report")?;
        drop(store);
        fs::write(p.workspace().join("report.md"),"# Actual report")?;
        fs::write(p.workspace().join("data.csv"),"x,y\n1,2")?;
        let project=ArchiveProject::inspect(lib.root(),p.root(),&guard)?;
        let page=project.list(None,None,true,&guard)?;
        let mut selected=ArchiveSelection::default();
        assert!(selected.select(&page,"unlisted",ResultFileRole::FinalReport).is_err());
        selected.select(&page,"report.md",ResultFileRole::FinalReport)?;
        selected.select(&page,"data.csv",ResultFileRole::Evidence)?;
        let request=selected.request("Result")?;
        // Mirror the GPUI job handoff: the one library writer moves
        // into the worker, then is returned together with its opaque stage.
        let project_job=project.clone();let request_job=request.clone();let guard_job=guard.clone();
        let (returned,review)=std::thread::spawn(move||{
            let result=project_job.prepare(&lib,request_job,true,&guard_job,&||true);
            (lib,result)
        }).join().expect("prepare worker panicked");
        lib=returned;let review=review?;
        let proof=review.view().clone();
        assert_eq!(review.preview_file("report.md",true,&||true)?,b"# Actual report");
        life.cancel();
        assert!(matches!(review.confirm(&mut lib,ArchiveConfirmation{candidate_unit_id:proof.preview.unit_id,review_sha256:proof.review_sha256,approved:true},&||true)?,ArchiveCommitOutcome::Denied{..}));
        assert!(lib.list()?.is_empty());
        let next=ArchiveLifetime::default();let g=next.guard();
        let review=project.prepare(&lib,request,true,&g,&||true)?;
        let proof=review.view().clone();
        let (returned,result)=std::thread::spawn(move||{
            let result=review.confirm(&mut lib,ArchiveConfirmation{candidate_unit_id:proof.preview.unit_id,review_sha256:proof.review_sha256,approved:true},&||true);
            (lib,result)
        }).join().expect("commit worker panicked");
        lib=returned;
        let ArchiveCommitOutcome::Published{selection}=result? else{panic!("Expected verified publication")};
        assert_eq!(lib.list()?.len(),1);
        let plan=crate::research_result_service::plan_restore(&lib,&selection.selected_unit_id,true,&||true)?;
        assert!(plan.new_workspace_required&&!plan.execution_authorized&&plan.exact_archived_files.len()==2);
        assert_eq!(fs::read(p.workspace().join("report.md"))?,b"# Actual report");
        Ok(())
    }
}
