//! Owner-only maintenance lease. History browsing needs neither this lease nor
//! a scheduler writer; only a reviewed manual checkpoint or restoration does.
use crate::{
    study_project::StudyProject,
    study_scheduler::StudyScheduleBinding,
    study_workspace::{WorkspaceLease,WorkspaceRights},
};
use anyhow::{ensure,Result};
use std::{fs::{self,File},path::{Path,PathBuf}};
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

#[cfg(all(test,target_os="linux"))]
mod tests{
    use super::*;
    use std::os::unix::fs::DirBuilderExt;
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
