//! Owner-only maintenance lease. History browsing needs neither this lease nor
//! a scheduler writer; only a reviewed manual checkpoint or restoration does.
use crate::{
    agent_chat_catalog::ChatPresence,
    study_project::StudyProject,
    study_scheduler::StudyScheduleBinding,
    study_workspace::{WorkspaceLease,WorkspaceRights,WorkspaceRootReview},
};
use anyhow::{ensure,Result};
use std::{fs::{self,File},path::{Path,PathBuf},sync::Arc};
use uuid::Uuid;

pub struct OwnerSnapshotLease {
    project:StudyProject,
    id:Uuid,
    generation:u64,
    workspace:WorkspaceLease,
    schedule_path:PathBuf,
    schedule:Option<(StudyScheduleBinding,File)>,
}
impl OwnerSnapshotLease {
    pub fn acquire(project:StudyProject,id:Uuid,generation:u64,owner_review:bool)->Result<Self>{
        ensure!(owner_review&&!id.is_nil()&&generation>0,"Exact owner snapshot maintenance request required");
        let snapshot=project.snapshot()?;
        ensure!(snapshot.id==id.to_string()&&snapshot.generation==generation,"Research selection changed");
        // The workspace lease exclusively fences all cooperating file writers.
        // The scheduler fence independently refuses active/interrupted tasks.
        let workspace=project.review_workspace()?.approve(true,WorkspaceRights::ALL)?;
        let schedule_path=project.root().join("schedule");
        let schedule=match fs::symlink_metadata(&schedule_path){
            Ok(_)=>{let binding=StudyScheduleBinding::open(&schedule_path)?;let fence=binding.relocation_fence()?;Some((binding,fence))},
            Err(e) if e.kind()==std::io::ErrorKind::NotFound=>None,
            Err(e)=>return Err(e.into()),
        };
        let owner=Self{project,id,generation,workspace,schedule_path,schedule};
        owner.verify_selection()?;
        Ok(owner)
    }
    pub fn workspace(&self)->&WorkspaceLease{&self.workspace}
    pub fn project_root(&self)->&Path{self.project.root()}
    pub fn verify_selection(&self)->Result<()> {
        let current=self.project.snapshot()?;
        ensure!(current.id==self.id.to_string()&&current.generation==self.generation,"Research changed after review");
        self.current()
    }
    pub fn current(&self)->Result<()> {
        self.project.revalidate()?;
        self.workspace.check_current()?;
        if let Some((binding,_))=&self.schedule {binding.current()?;}
        else {ensure!(matches!(fs::symlink_metadata(&self.schedule_path),Err(e) if e.kind()==std::io::ErrorKind::NotFound),"Research scheduler appeared during maintenance");}
        Ok(())
    }
}

/// Exact persisted independent conversation binding. Reuses the owner's
/// already-held ChatPresence; browsing does not grant a workspace lease or
/// create a catalog. Association/identity changes are rejected.
#[derive(Clone)]
pub struct ChatSnapshotBinding {
    presence:Arc<ChatPresence>,
    root:PathBuf,
    library:PathBuf,
    id:Uuid,
}
impl ChatSnapshotBinding {
    pub fn prepare(presence:Arc<ChatPresence>,root:PathBuf,library:PathBuf)->Result<Self>{
        let id=Uuid::parse_str(presence.id())?;
        ensure!(!id.is_nil()&&root.is_absolute()&&library.is_absolute(),"Invalid independent snapshot scope");
        Ok(Self{presence,root,library,id})
    }
    pub fn id(&self)->Uuid{self.id}
    pub fn chat_id(&self)->&str{self.presence.id()}
    pub fn workspace_root(&self)->&Path{&self.root}
    pub fn matches_presence(&self,current:&Arc<ChatPresence>)->bool{Arc::ptr_eq(&self.presence,current)}
    pub fn verify(&self)->Result<()>{
        self.presence.verify_independent_workspace(&self.root)?;
        crate::study_project::validate_disjoint(&self.root,&self.library)
    }
    pub fn acquire(&self,owner_review:bool)->Result<OwnerChatSnapshotLease>{
        ensure!(owner_review,"Exact owner chat workspace maintenance request required");
        self.verify()?;
        let workspace=WorkspaceRootReview::new(self.id,&self.root,&self.library)?.approve(true,WorkspaceRights::ALL)?;
        let out=OwnerChatSnapshotLease{binding:self.clone(),workspace};
        out.verify_selection()?;Ok(out)
    }
}
/// No research schedule is manufactured for an independent conversation.
/// The held presence and the exclusive exact workspace lease fence all
/// cooperating session/association writers until the reviewed job finishes.
pub struct OwnerChatSnapshotLease {binding:ChatSnapshotBinding,workspace:WorkspaceLease}
impl OwnerChatSnapshotLease{
    pub fn workspace(&self)->&WorkspaceLease{&self.workspace}
    pub fn verify_selection(&self)->Result<()>{self.current()}
    pub fn current(&self)->Result<()>{
        self.binding.verify()?;
        self.workspace.check_current()
    }
}

#[cfg(all(test,target_os="linux"))]
mod tests{
    use super::*;
    use std::os::unix::fs::DirBuilderExt;
    #[test]
    fn independent_chat_binding_cannot_adopt_another_chat_or_second_writer()->Result<()>{
        use crate::agent_chat_catalog::{ChatCatalog,ChatBody};
        let tmp=tempfile::tempdir_in(std::env::current_dir()?)?;
        let library=tmp.path().join("library");fs::DirBuilder::new().mode(0o700).create(&library)?;
        let base=tmp.path().join("chats");let db_path=tmp.path().join("catalog.sqlite");
        let mut db=ChatCatalog::open(&db_path)?;
        let first=ChatCatalog::new_id();let second=ChatCatalog::new_id();
        db.create_independent_at(&first,&ChatBody::default(),&base,&library)?;
        db.create_independent_at(&second,&ChatBody::default(),&base,&library)?;
        let held=Arc::new(db.hold(&first)?);
        let root=db.independent_workspace(&first)?;
        let other=db.independent_workspace(&second)?;
        let wrong=ChatSnapshotBinding::prepare(held.clone(),other,library.clone())?;
        assert!(wrong.verify().is_err());
        let exact=ChatSnapshotBinding::prepare(held.clone(),root,library.clone())?;
        assert!(exact.matches_presence(&held));exact.verify()?;
        assert!(exact.acquire(false).is_err());
        let owner=exact.acquire(true)?;
        assert!(exact.acquire(true).is_err());
        owner.verify_selection()?;drop(owner);
        assert!(exact.acquire(true).is_ok());
        Ok(())
    }
    #[test]
    fn exact_idle_owner_fences_second_writer()->Result<()>{
        let tmp=tempfile::tempdir_in(std::env::current_dir()?)?;
        let base=tmp.path().join("studies");let library=tmp.path().join("library");
        for p in [&base,&library]{fs::DirBuilder::new().mode(0o700).create(p)?;}
        let p=StudyProject::create(&base,&library,"Test","Fixture")?;
        let state=p.snapshot()?;let id=Uuid::parse_str(&state.id)?;
        assert!(OwnerSnapshotLease::acquire(p.clone(),id,state.generation,false).is_err());
        assert!(OwnerSnapshotLease::acquire(p.clone(),Uuid::new_v4(),state.generation,true).is_err());
        let owner=OwnerSnapshotLease::acquire(p.clone(),id,state.generation,true)?;
        assert!(p.review_workspace()?.approve(true,WorkspaceRights::ALL).is_err());
        owner.verify_selection()?;
        fs::create_dir(p.root().join("schedule"))?;
        assert!(owner.current().is_err());
        fs::remove_dir(p.root().join("schedule"))?;
        drop(owner);
        assert!(p.review_workspace()?.approve(true,WorkspaceRights::READ_ONLY).is_ok());
        Ok(())
    }
}
