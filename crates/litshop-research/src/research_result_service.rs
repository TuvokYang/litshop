//! Owner-facing application service for sealed research result literature.
//! It delegates publication and recovery proof to the existing Core writer
//! and the staged ResearchArchiveReview. No API/Agent capability is issued
//! here. An application handler must authenticate its owner before calling
//! a method with owner_approved=true; JSON identities/digests are not grants.
use crate::{
    research_result::{ArchivePreview, ArchivedFile, ResearchArchiveReview, ResearchResultManifest,
        ResultFileRole, ResultFileSelection, WorkspaceSnapshotRef},
    study_project::StudyProject,
    study_scheduler::StudyStore,
    study_workspace::{WorkspaceRights,WorkspaceLease,EntryKind,RelativePath},
};
use anyhow::{ensure,Context,Result};
use litshop_core::{Library,RESEARCH_RESULT_ITEM_TYPE};
use serde::{Deserialize,Serialize};

const MAX_PAGE:usize=128;

#[derive(Clone,Debug,PartialEq,Eq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArchiveRequest{
    pub title:String,pub selected:Vec<ArchiveFileRequest>,
    #[serde(default,skip_serializing_if="Option::is_none")]
    pub remote_snapshot:Option<WorkspaceSnapshotRef>,
}
#[derive(Clone,Debug,PartialEq,Eq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArchiveFileRequest{pub path:String,pub role:ResultFileRole}

#[derive(Clone,Debug,PartialEq,Eq,Serialize)]
pub struct ArchiveReviewView{
    pub preview:ArchivePreview,
    pub review_sha256:String,
}
/// An opaque, nonserializable, one-shot stage owned by the application. An
/// owner modal may keep this object privately and show only ArchiveReviewView.
pub struct PendingArchive{
    review:ResearchArchiveReview,
    view:ArchiveReviewView,
}
#[derive(Clone,Debug,PartialEq,Eq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArchiveConfirmation{
    pub candidate_unit_id:String,pub review_sha256:String,pub approved:bool,
}
#[derive(Clone,Debug,PartialEq,Eq,Serialize)]
pub struct ResultSummary{
    pub unit_id:String,pub revision:u64,pub title:String,
    pub project_id:String,pub project_generation:u64,pub schedule_revision:u64,
    pub report_path:String,pub file_count:usize,pub total_bytes:u64,
    pub owner_confirmed_ms:u64,pub review_sha256:String,
}
#[derive(Clone,Debug,PartialEq,Eq,Serialize)]
pub struct ResultPage{
    /// A validated manifest projection, not a payload verification receipt.
    pub items:Vec<ResultSummary>,pub total:usize,pub next_offset:Option<usize>,
}
#[derive(Clone,Debug,PartialEq,Eq,Serialize)]
pub struct ResultSelection{
    pub summary:ResultSummary,pub manifest:ResearchResultManifest,
    /// UI selects this stable native library record (not a name or path).
    pub selected_unit_id:String,
}
#[derive(Clone,Debug,PartialEq,Eq,Serialize)]
#[serde(tag="status",rename_all="snake_case")]
pub enum ArchiveCommitOutcome{
    Published{selection:ResultSelection},
    Denied{candidate_unit_id:String},
    /// A failure/late cancellation may follow the canonical rename.
    /// Never automatically retry: inspect this candidate ID or explicitly
    /// rebuild the index, which remains derivable from .lit units.
    NeedsInspection{candidate_unit_id:String,expected_review_sha256:String},
}

fn summary(m:&ResearchResultManifest)->Result<ResultSummary>{
    let c=&m.contents;
    let report=c.files.iter().find(|f|f.role==ResultFileRole::FinalReport).context("Archive report missing")?;
    let bytes=c.files.iter().try_fold(0u64,|n,f|n.checked_add(f.size)).context("Archive size overflow")?;
    Ok(ResultSummary{unit_id:m.unit_id.clone(),revision:m.unit_revision,title:c.title.clone(),project_id:c.project_id.clone(),
        project_generation:c.project_generation,schedule_revision:c.schedule_revision,report_path:report.path.clone(),file_count:c.files.len(),
        total_bytes:bytes,owner_confirmed_ms:m.owner_confirmed_ms,review_sha256:m.reviewed_sha256.clone()})
}
pub fn prepare_archive(library:&Library,project:&StudyProject,store:&StudyStore,request:ArchiveRequest,owner_approved:bool,current:&dyn Fn()->bool)->Result<PendingArchive>{
    let review=ResearchArchiveReview::prepare_with_snapshot(library,project,store,&request.title,
        request.selected.into_iter().map(|f|ResultFileSelection{path:f.path,role:f.role}).collect(),
        request.remote_snapshot,owner_approved,current)?;
    let view=ArchiveReviewView{preview:review.preview().clone(),review_sha256:review.preview().review_sha256()?};
    Ok(PendingArchive{review,view})
}
impl PendingArchive{
    pub fn view(&self)->&ArchiveReviewView{&self.view}
    pub(crate) fn bind_proposal(self,id:&str)->Result<Self>{
        let review=self.review.bind_proposal(id)?;
        let view=ArchiveReviewView{preview:review.preview().clone(),review_sha256:review.preview().review_sha256()?};
        Ok(Self{review,view})
    }
    /// Optional owner-only evidence preview. Only previously selected bytes
    /// matching the same review digest can be shown; not an arbitrary read.
    pub fn read_selected_file(&self,relative:&str,owner_approved:bool,current:&dyn Fn()->bool)->Result<Vec<u8>>{
        self.review.review_selected_file(relative,owner_approved,current)
    }
    pub fn cancel(self)->ArchiveCommitOutcome{
        ArchiveCommitOutcome::Denied{candidate_unit_id:self.view.preview.unit_id.clone()}
    }
    /// Consumes the one-shot stage even on failure. Approval must match the
    /// actual displayed candidate ID and digest and the current owner scope.
    pub fn confirm(self,library:&mut Library,project:&StudyProject,store:&StudyStore,confirmation:ArchiveConfirmation,current:&dyn Fn()->bool)->Result<ArchiveCommitOutcome>{
        let id=self.view.preview.unit_id.clone();let hash=self.view.review_sha256.clone();
        if !confirmation.approved||!current(){return Ok(self.cancel());}
        ensure!(confirmation.candidate_unit_id==id&&confirmation.review_sha256==hash,"Confirmation does not match the exact archive preview");
        if let Some(proposal_id)=&self.view.preview.contents.proposal_id{
            // Return a definite AlreadyPublished denial (with the actual
            // canonical result ID) before any attempt to publish this
            // candidate. The archive core repeats the guard at commit.
            crate::research_result_tools::ensure_proposal_unpublished(library,&self.view.preview.contents.project_id,proposal_id,current)?;
            let p=crate::research_result_tools::proposal_current(project,store,proposal_id)?;
            ensure!(crate::research_result_tools::proposal_matches(&p,&self.view.preview),"Result proposal changed after review");
        }
        let result=self.review.archive(library,project,store,&hash,true,current);
        // If the canonical unit exists despite a late failure, only return a
        // usable selection after verifying it and the exact reviewed seal.
        // A canceled caller receives a recoverable inspection receipt.
        if current(){
            if let Ok(selection)=select_result(library,&id,true,current){
                if selection.summary.review_sha256==hash&&(result.as_ref().is_ok_and(|r|r==&id)||result.is_err()){
                    return Ok(ArchiveCommitOutcome::Published{selection});
                }
            }
        }
        Ok(ArchiveCommitOutcome::NeedsInspection{candidate_unit_id:id,expected_review_sha256:hash})
    }
}
/// Enumerate indexed canonical identities without silently skipping an
/// incomplete projection or a corrupt claimed research-result manifest.
pub fn list_results(library:&Library,project_id:Option<&str>,offset:usize,limit:usize,current:&dyn Fn()->bool)->Result<ResultPage>{
    ensure!((1..=MAX_PAGE).contains(&limit)&&current(),"Invalid or canceled archive page");
    let mut items=Vec::new();let mut total=0usize;
    // Stable ID ordering (Core's list_unit_ids is ordered by exact UUID).
    // Apply the filter before paging; unrelated ordinary literature remains untouched.
    for id in library.list_unit_ids()?{
        ensure!(current(),"Archive list canceled");
        let m=library.load(&id)?;
        if m.deleted||m.metadata.item_type.as_deref()!=Some(RESEARCH_RESULT_ITEM_TYPE){continue;}
        let manifest=ResearchResultManifest::from_unit(&m)?;
        if project_id.is_some_and(|p|p!=manifest.contents.project_id){continue;}
        if total>=offset&&items.len()<limit{items.push(summary(&manifest)?);}
        total=total.checked_add(1).context("Archive page count overflow")?;
    }
    ensure!(current(),"Archive list canceled");
    let next_offset=offset.checked_add(items.len()).filter(|n|*n<total&&!items.is_empty());
    Ok(ResultPage{items,total,next_offset})
}
/// Explicit selection verifies the canonical unit and all payloads. Never
/// return a damaged package as verified merely because the index lists it.
pub fn select_result(library:&Library,id:&str,owner_approved:bool,current:&dyn Fn()->bool)->Result<ResultSelection>{
    ensure!(owner_approved&&current(),"Explicit current result selection required");
    let m=library.load(id)?;
    let manifest=ResearchResultManifest::from_unit(&m)?;
    library.verify_unit(id)?;
    ensure!(current()&&library.load(id)?==m,"Result changed during selection");
    // Index may be stale after an interrupted post-rename projection. Do not
    // return a selectable item until the ordinary local library can see it.
    ensure!(library.list()?.iter().any(|item|item.id==id&&item.revision==m.revision),"Result index requires reconciliation");
    let summary=summary(&manifest)?;
    Ok(ResultSelection{summary,manifest,selected_unit_id:id.to_owned()})
}
/// Rebuild only derived local indexes with explicit owner approval; never
/// delete/replace a literature unit or re-run the archiving transaction.
pub fn rebuild_result_index(library:&mut Library,owner_approved:bool,current:&dyn Fn()->bool)->Result<()>{
    ensure!(owner_approved&&current(),"Explicit current index recovery required");
    library.rebuild_index()?;
    ensure!(current(),"Index rebuild completed; selection canceled");
    Ok(())
}
pub fn rebuild_and_select(library:&mut Library,id:&str,owner_approved:bool,current:&dyn Fn()->bool)->Result<ResultSelection>{
    rebuild_result_index(library,owner_approved,current)?;
    select_result(library,id,owner_approved,current)
}

#[derive(Clone,Debug,PartialEq,Eq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResultRestorePlan{
    pub result_unit_id:String,pub result_revision:u64,pub review_sha256:String,
    pub original_project_id:String,pub original_workspace_id:String,
    pub preferred_remote_snapshot:Option<WorkspaceSnapshotRef>,
    /// A portable reference is not a verified remote snapshot.
    pub remote_snapshot_verified:bool,
    pub exact_archived_files:Vec<ArchivedFile>,
    pub unknown_unarchived_workspace_state:bool,
    pub new_workspace_required:bool,
    pub execution_authorized:bool,
}
pub fn plan_restore(library:&Library,id:&str,owner_approved:bool,current:&dyn Fn()->bool)->Result<ResultRestorePlan>{
    let selected=select_result(library,id,owner_approved,current)?;
    let recovery=selected.manifest.recovery_plan();
    Ok(ResultRestorePlan{result_unit_id:id.into(),result_revision:selected.summary.revision,review_sha256:selected.summary.review_sha256,
        original_project_id:recovery.project_id,original_workspace_id:recovery.workspace_id,preferred_remote_snapshot:recovery.preferred_remote_snapshot,
        remote_snapshot_verified:false,exact_archived_files:recovery.exact_archived_files,
        unknown_unarchived_workspace_state:true,new_workspace_required:true,execution_authorized:false})
}
/// An inspection receipt, not write/execute authority. Any later restoration
/// must take a fresh owner-reviewed writer and revalidate the exact directory.
#[derive(Clone,Debug,PartialEq,Eq,Serialize)]
pub struct RestoreDestinationInspection{
    pub plan:ResultRestorePlan,pub destination_project_id:String,pub destination_generation:u64,pub checked_empty:bool,
    pub restore_authorized:bool,
}
// StudyProject now creates workspace/tmp for every new project. Only that
// exact empty directory is part of a fresh destination. Never skip hidden,
// uninspectable, nonempty, alias or dependency state during this review.
fn fresh_restore_workspace(lease:&WorkspaceLease)->Result<bool>{
    let safe=|list:&crate::study_workspace::WorkspaceList|
        !list.truncated&&list.skipped_unsafe==0&&list.skipped_sensitive==0&&list.dependency_links.is_empty();
    let entries=lease.portable_list_after(None,None,2)?;
    if !safe(&entries){return Ok(false)}
    match entries.entries.as_slice(){
        []=>Ok(true),
        [entry] if entry.path=="tmp"&&entry.kind==EntryKind::Directory=>{
            let path=RelativePath::new("tmp")?;
            let children=lease.portable_list_after(Some(&path),None,1)?;
            Ok(safe(&children)&&children.entries.is_empty())
        }
        _=>Ok(false),
    }
}
/// Accept only a newly created independent managed project directory, with
/// no previous task state, data, aliases, or inaccessible files. No original
/// workspace is recreated or populated by this service.
pub fn validate_restore_destination(library:&Library,target:&StudyProject,plan:&ResultRestorePlan,owner_approved:bool,current:&dyn Fn()->bool)->Result<RestoreDestinationInspection>{
    ensure!(owner_approved&&current()&&target.bound_library()==library.root(),"Explicit destination inspection required");
    ensure!(*plan==plan_restore(library,&plan.result_unit_id,true,current)?,"Restore plan changed; review again");
    let snapshot=target.snapshot()?;
    ensure!(snapshot.id!=plan.original_project_id&&snapshot.id!=plan.original_workspace_id&&snapshot.generation==1&&snapshot.references.is_empty()&&snapshot.agent_bindings.is_empty(),"Restore requires a fresh independent managed study");
    // symlink_metadata also rejects a broken symlink instead of treating it
    // as an empty/missing scheduler directory.
    match std::fs::symlink_metadata(target.root().join("schedule")){
        Err(e) if e.kind()==std::io::ErrorKind::NotFound=>{},_=>anyhow::bail!("Destination already has research task state"),
    }
    let lease=target.review_workspace()?.approve(true,WorkspaceRights::READ_ONLY)?;
    ensure!(fresh_restore_workspace(&lease)?,"Destination workspace is not empty or contains unknown entries");
    lease.check_current()?;
    ensure!(fresh_restore_workspace(&lease)?
        &&std::fs::symlink_metadata(target.root().join("schedule")).is_err_and(|e|e.kind()==std::io::ErrorKind::NotFound)
        &&target.snapshot()?==snapshot&&current(),"Destination changed during inspection");
    Ok(RestoreDestinationInspection{plan:plan.clone(),destination_project_id:snapshot.id,destination_generation:snapshot.generation,checked_empty:true,restore_authorized:false})
}

#[cfg(all(test,target_os="linux"))]
mod application_tests{
    use super::*;
    use crate::study_scheduler::{TaskSpec,TaskStatus,TodoStatus};
    use std::{collections::BTreeMap,fs};
    fn setup()->Result<(tempfile::TempDir,Library,StudyProject,StudyStore)>{
        let root=std::env::var_os("LITSHOP_TEST_ARCHIVE_EXT_ROOT").context("Use a test-only supported filesystem")?;
        let dir=tempfile::tempdir_in(root)?;
        let library=Library::open(dir.path().join("library"))?;
        let project=StudyProject::create(&dir.path().join("projects"),library.root(),"Service fixture","")?;
        fs::create_dir(project.root().join("schedule"))?;
        let store=StudyStore::create(&project.root().join("schedule"),"Fixture","Local synthetic evidence")?;
        fs::write(project.workspace().join("report.md"),b"# Final report\nOwner evidence")?;
        fs::write(project.workspace().join("reproduce.py"),b"assert 2 + 2 == 4\n")?;
        fs::write(project.workspace().join("unselected.txt"),b"Not included")?;
        Ok((dir,library,project,store))
    }
    fn complete(store:&mut StudyStore)->Result<()>{
        let id=store.add_task(TaskSpec{prompt_config:None, title:"Verify fixture".into(),prompt:"Synthetic".into(),dependencies:vec![],parent_id:None})?;
        let snap=store.snapshot()?;let task=snap.tasks.iter().find(|t|t.id==id).unwrap();
        let todo=store.add_todo(snap.revision,&id,task.revision,None,"Inspect evidence",&||true)?;
        let run=store.claim_ready(1,&BTreeMap::from([(id.clone(),task.revision)]))?.remove(0).run_id;
        store.mark_running(&id,&run)?;
        let dash=store.dashboard()?;let rev=dash.schedule.tasks.iter().find(|t|t.id==id).unwrap().revision;
        let todo_rev=dash.todos.iter().find(|t|t.id==todo).unwrap().revision;
        store.set_todo_status(dash.schedule.revision,&id,rev,Some(run.clone()),&todo,todo_rev,TodoStatus::Running,"Owner start",&||true)?;
        let dash=store.dashboard()?;let todo_rev=dash.todos.iter().find(|t|t.id==todo).unwrap().revision;
        store.set_todo_status(dash.schedule.revision,&id,rev,Some(run.clone()),&todo,todo_rev,TodoStatus::Done,"Owner checked",&||true)?;
        store.finish(&id,&run,TaskStatus::Succeeded,"Fixture result")
    }
    fn request()->ArchiveRequest{ArchiveRequest{title:"Service Result".into(),selected:vec![
        ArchiveFileRequest{path:"report.md".into(),role:ResultFileRole::FinalReport},
        ArchiveFileRequest{path:"reproduce.py".into(),role:ResultFileRole::Script}],remote_snapshot:None}}
    fn confirm(p:&PendingArchive,approved:bool)->ArchiveConfirmation{ArchiveConfirmation{candidate_unit_id:p.view().preview.unit_id.clone(),review_sha256:p.view().review_sha256.clone(),approved}}

    #[test]
    #[ignore="Requires explicitly selected verified local workspace test filesystem"]
    fn owner_service_roundtrip_list_select_rebuild_and_new_destination_plan()->Result<()>{
        let(dir,mut lib,project,mut store)=setup()?;complete(&mut store)?;
        let ordinary=lib.create("Ordinary unrelated literature")?;
        let initial=lib.list()?.len();
        let mut req=request();let project_id=project.snapshot()?.id;
        req.remote_snapshot=Some(WorkspaceSnapshotRef{workspace_id:project_id.clone(),revision_id:uuid::Uuid::new_v4().to_string(),manifest_sha256:"a".repeat(64)});
        let p=prepare_archive(&lib,&project,&store,req,true,&||true)?;
        assert_eq!(p.view().preview.contents.todos.len(),1);
        assert_eq!(p.view().preview.contents.todos[0].status,TodoStatus::Done);
        assert_eq!(lib.list()?.len(),initial);
        assert_eq!(p.read_selected_file("report.md",true,&||true)?,b"# Final report\nOwner evidence");
        assert!(p.read_selected_file("unselected.txt",true,&||true).is_err());
        assert!(p.read_selected_file("report.md",false,&||true).is_err());
        let proof=confirm(&p,true);let id=proof.candidate_unit_id.clone();
        let ArchiveCommitOutcome::Published{selection}=p.confirm(&mut lib,&project,&store,proof,&||true)?else{panic!("Verified archive not published")};
        assert_eq!(selection.selected_unit_id,id);assert_eq!(selection.summary.project_id,project_id);
        assert_eq!(selection.summary.report_path,"report.md");assert_eq!(selection.summary.file_count,2);
        assert_eq!(list_results(&lib,None,0,1,&||true)?.items,vec![selection.summary.clone()]);
        assert_eq!(list_results(&lib,Some(&project_id),1,1,&||true)?.total,1);
        assert_eq!(list_results(&lib,Some("different project"),0,10,&||true)?.total,0);
        assert!(list_results(&lib,None,0,0,&||true).is_err());
        assert!(select_result(&lib,&ordinary,false,&||true).is_err());
        assert!(select_result(&lib,&ordinary,true,&||true).is_err());
        assert!(rebuild_and_select(&mut lib,&id,false,&||true).is_err());
        assert_eq!(rebuild_and_select(&mut lib,&id,true,&||true)?,selection);
        // The archived bytes are independent of further source changes.
        fs::write(project.workspace().join("report.md"),b"Later workspace version")?;
        assert_eq!(crate::research_result::read_archived_file(&lib,&id,"report.md",true)?,b"# Final report\nOwner evidence");
        let plan=plan_restore(&lib,&id,true,&||true)?;
        assert!(plan.preferred_remote_snapshot.is_some()&&!plan.remote_snapshot_verified&&!plan.execution_authorized&&plan.unknown_unarchived_workspace_state&&plan.new_workspace_required);
        assert!(validate_restore_destination(&lib,&project,&plan,true,&||true).is_err());
        let fresh=StudyProject::create(&dir.path().join("recoveries"),lib.root(),"Recovered draft","")?;
        let check=validate_restore_destination(&lib,&fresh,&plan,true,&||true)?;
        assert!(check.checked_empty&&!check.restore_authorized);
        assert_ne!(check.destination_project_id,project_id);
        let tmp=fresh.workspace().join("tmp").join("existing.tmp");
        fs::write(&tmp,b"Do not overwrite temporary state")?;
        assert!(validate_restore_destination(&lib,&fresh,&plan,true,&||true).is_err());
        assert_eq!(fs::read(&tmp)?,b"Do not overwrite temporary state");
        fs::remove_file(&tmp)?;
        let hidden=fresh.workspace().join(".env");
        fs::write(&hidden,b"PRIVATE_TEST_VALUE=not-a-real-key")?;
        assert!(validate_restore_destination(&lib,&fresh,&plan,true,&||true).is_err());
        fs::remove_file(&hidden)?;
        assert!(!fresh.workspace().join("report.md").exists(),"Planning must not restore or execute");
        let mut forged=plan.clone();forged.execution_authorized=true;
        assert!(validate_restore_destination(&lib,&fresh,&forged,true,&||true).is_err());
        fs::write(fresh.workspace().join("existing.txt"),b"Do not replace")?;
        assert!(validate_restore_destination(&lib,&fresh,&plan,true,&||true).is_err());
        assert_eq!(fs::read(fresh.workspace().join("existing.txt"))?,b"Do not replace");
        assert_eq!(fs::read(project.workspace().join("report.md"))?,b"Later workspace version");
        Ok(())
    }
    #[test]
    #[ignore="Requires explicitly selected verified local workspace test filesystem"]
    fn service_denial_stale_preview_and_cancel_never_publish_or_replace_workspace()->Result<()>{
        let(_dir,mut lib,project,mut store)=setup()?;
        assert!(prepare_archive(&lib,&project,&store,request(),true,&||true).is_err());
        complete(&mut store)?;
        assert!(prepare_archive(&lib,&project,&store,request(),false,&||true).is_err());
        let p=prepare_archive(&lib,&project,&store,request(),true,&||true)?;
        assert!(matches!(p.cancel(),ArchiveCommitOutcome::Denied{..}));
        let p=prepare_archive(&lib,&project,&store,request(),true,&||true)?;
        let mut bad=confirm(&p,true);bad.review_sha256="0".repeat(64);
        assert!(p.confirm(&mut lib,&project,&store,bad,&||true).is_err());
        let p=prepare_archive(&lib,&project,&store,request(),true,&||true)?;
        let proof=confirm(&p,true);
        assert!(matches!(p.confirm(&mut lib,&project,&store,proof,&||false)?,ArchiveCommitOutcome::Denied{..}));
        let p=prepare_archive(&lib,&project,&store,request(),true,&||true)?;
        fs::write(project.workspace().join("report.md"),b"Changed since review")?;
        assert!(p.read_selected_file("report.md",true,&||true).is_err());
        let proof=confirm(&p,true);let id=proof.candidate_unit_id.clone();
        let outcome=p.confirm(&mut lib,&project,&store,proof,&||true)?;
        assert!(matches!(outcome,ArchiveCommitOutcome::NeedsInspection{candidate_unit_id,..} if candidate_unit_id==id));
        assert_eq!(list_results(&lib,None,0,10,&||true)?.total,0);
        assert_eq!(fs::read(project.workspace().join("report.md"))?,b"Changed since review");
        assert_eq!(fs::read(project.workspace().join("reproduce.py"))?,b"assert 2 + 2 == 4\n");
        Ok(())
    }
}
