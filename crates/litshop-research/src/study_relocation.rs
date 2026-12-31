//! Offline whole-project relocation. Parent inclusion gives access to the
//! authoritative binding, not to an agent-visible path chooser.
use super::*;
use crate::study_workspace::WorkspaceRights;
use crate::study_scheduler::StudyScheduleBinding;

/// A host-reviewed, one-study transaction. Never deserialize this from an
/// agent or RPC request. The host closes all task/chat/preview writers first.
pub struct StudyRelocation {
    source: StudyProject,
    snapshot: StudySnapshot,
    source_base: PathBuf,
    source_base_id: Identity,
    destination_base: PathBuf,
    destination_base_id: Identity,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all="snake_case")]
pub enum RelocationState {
    AtSource,
    AtDestination,
}
/// Safe structured result; no absolute paths, credentials or role profiles.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StudyRelocationReceipt {
    pub project_id: String,
    pub generation: u64,
    pub state: RelocationState,
    pub durable: bool,
    pub verified: bool,
}

impl StudyProject {
    /// Exact destination is always the chosen folder plus the original study
    /// UUID. Do not create missing parents or replace any existing directory.
    pub fn review_relocation(&self, destination_base: &Path) -> Result<StudyRelocation> {
        self.revalidate()?;
        ensure!(self.selection_file_id.is_none() && self.workspace == self.root.join(WORKSPACE_DIR),
            "external workspace requires explicit verified whole-study consolidation before relocation");
        validate_disjoint(destination_base, &self.library)?;
        validate_disjoint(destination_base, &self.root)?;
        let destination_base=canonical_directory(destination_base)?;
        let source_base=self.root.parent().context("missing project parent")?.to_owned();
        ensure!(destination_base!=source_base,"research is already in that location");
        let snapshot=self.snapshot()?;
        let target=destination_base.join(&snapshot.id);
        absent(&target)?;
        let source_base_id=path_identity(&source_base,true)?;
        let destination_base_id=path_identity(&destination_base,true)?;
        ensure!(self.root_id.0==destination_base_id.0,"cross-volume relocation requires verified portable archive migration");
        Ok(StudyRelocation{source:self.clone(),snapshot,source_base,source_base_id,destination_base,destination_base_id})
    }
}

fn absent(path:&Path)->Result<()>{
    match fs::symlink_metadata(path) {
        Err(e) if e.kind()==std::io::ErrorKind::NotFound=>Ok(()),
        Err(_)=>bail!("unable to inspect relocation destination"),
        Ok(_)=>bail!("relocation destination already exists"),
    }
}
fn exists(path:&Path)->Result<bool>{
    match fs::symlink_metadata(path) {
        Err(e) if e.kind()==std::io::ErrorKind::NotFound=>Ok(false),
        Err(_)=>bail!("unable to inspect relocation location"),
        Ok(m)=>{no_link(&m)?;ensure!(m.is_dir(),"invalid research directory");Ok(true)}
    }
}
/// Persist only in a private device-local migration journal. This contains
/// no path and cannot authorize a move or an Agent tool. The host retains
/// the separately reviewed source/destination directory choices.
#[derive(Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StudyRelocationTicket {
    version:u8,
    project_id:String,
    generation:u64,
    snapshot_sha256:String,
    root:Identity,
    workspace:Identity,
    project_lock:Identity,
    library:Identity,
    source_parent:Identity,
    target_parent:Identity,
}
fn state_digest(s:&StudySnapshot)->Result<String>{
    Ok(format!("{:x}",Sha256::digest(serde_json::to_vec(s)?)))
}
impl StudyRelocation {
    pub fn recovery_ticket(&self)->Result<StudyRelocationTicket>{
        Ok(StudyRelocationTicket{version:1,project_id:self.snapshot.id.clone(),
            generation:self.snapshot.generation,snapshot_sha256:state_digest(&self.snapshot)?,
            root:self.source.root_id,workspace:self.source.workspace_id,project_lock:self.source.lock_id,
            library:self.source.library_id,source_parent:self.source_base_id,target_parent:self.destination_base_id})
    }

    /// Reconstruct an exact owner-reviewed transaction after app restart. No
    /// moves, auto-recovery, or metadata edits are made here. Both parent
    /// directories must still exist and the only surviving study must retain
    /// the same bound physical IDs and complete committed project state.
    pub fn recover(ticket:StudyRelocationTicket,from:&Path,to:&Path,library:&Path)->Result<Self>{
        ensure!(ticket.version==1 && ticket.generation>0,"unsupported relocation review");
        check_uuid(&ticket.project_id)?;
        let source_base=canonical_directory(from)?;
        let destination_base=canonical_directory(to)?;
        ensure!(source_base!=destination_base && path_identity(&source_base,true)?==ticket.source_parent
            &&path_identity(&destination_base,true)?==ticket.target_parent
            &&path_identity(library,true)?==ticket.library,"reviewed relocation parents or library changed");
        let source_root=source_base.join(&ticket.project_id);
        let destination=destination_base.join(&ticket.project_id);
        let survivor=match (exists(&source_root)?,exists(&destination)?) {
            (true,false)=>&source_root,
            (false,true)=>&destination,
            _=>bail!("ambiguous or missing relocation; preserve both locations"),
        };
        let mut source=StudyProject::open(survivor,library)?;
        ensure!(source.selection_file_id.is_none()&&source.root_id==ticket.root
            &&source.workspace_id==ticket.workspace&&source.lock_id==ticket.project_lock,
            "relocated study physical identity differs from reviewed ticket");
        let snapshot=source.snapshot()?;
        ensure!(snapshot.id==ticket.project_id&&snapshot.generation==ticket.generation
            &&state_digest(&snapshot)?==ticket.snapshot_sha256,"relocated study metadata differs from reviewed ticket");
        // A recovered transaction records the original source name even when
        // it is absent; the stale source cannot be used as a live grant.
        source.root=source_root;source.workspace=source.root.join(WORKSPACE_DIR);
        let this=Self{source,snapshot,source_base,source_base_id:ticket.source_parent,
            destination_base,destination_base_id:ticket.target_parent};
        this.inspect()?;
        Ok(this)
    }
    fn target(&self)->PathBuf{self.destination_base.join(&self.snapshot.id)}
    fn validate_bases(&self)->Result<()>{
        ensure!(path_identity(&self.source_base,true)?==self.source_base_id && path_identity(&self.destination_base,true)?==self.destination_base_id,"reviewed relocation destination changed");
        validate_disjoint(&self.destination_base,&self.source.library)?;
        Ok(())
    }
    /// Inspect the exact original physical directory at either location. No
    /// file is created/changed; two locations or an unrelated UUID fail closed.
    /// After a process restart retain the reviewed destination and expected
    /// identity in the host journal, never infer a move solely from a UUID.
    pub fn inspect(&self)->Result<StudyRelocationReceipt>{
        self.validate_bases()?;
        let target=self.target();
        let (state,root)=match (exists(&self.source.root)?,exists(&target)?) {
            (true,false)=>(RelocationState::AtSource,&self.source.root),
            (false,true)=>(RelocationState::AtDestination,&target),
            _=>bail!("ambiguous or missing relocation; preserve both locations"),
        };
        ensure!(path_identity(root,true)?==self.source.root_id
            &&path_identity(&root.join(WORKSPACE_DIR),true)?==self.source.workspace_id
            &&path_identity(&root.join(LOCK_FILE),false)?==self.source.lock_id,"relocation identity changed");
        let p=StudyProject::open(root,&self.source.library)?;
        ensure!(p.snapshot()?==self.snapshot,"relocation generation changed");
        Ok(self.receipt(state,false,true))
    }
    /// Rebind device-local chats only after the committed physical relocation
    /// is independently observed. Repeat after a transient catalog conflict;
    /// the same validated destination is idempotent.
    pub fn rebind_chats(&self,catalog:&mut crate::agent_chat_catalog::ChatCatalog)->Result<usize>{
        ensure!(self.inspect()?.state==RelocationState::AtDestination,"research has not relocated");
        catalog.relocate_project(&self.snapshot.id,&self.source.root,&self.target(),self.snapshot.generation)
    }
    fn receipt(&self,state:RelocationState,durable:bool,verified:bool)->StudyRelocationReceipt{
        StudyRelocationReceipt{project_id:self.snapshot.id.clone(),generation:self.snapshot.generation,state,durable,verified}
    }
    /// Atomic rename, not a recursive copy or a workspace rebind.
    /// 'idle' is supplied by the host lifecycle owner, never by model content.
    /// Independently fences existing scheduler and workspace writers. If the
    /// move succeeds but synchronization or post-validation fails, return a
    /// destination receipt requiring inspection; do not retry or overwrite.
    pub fn commit(&self, approved:bool, idle:bool)->Result<StudyRelocationReceipt>{
        ensure!(approved && idle,"research relocation requires approval and inactive sessions");
        self.validate_bases()?;
        absent(&self.target())?;
        let review=self.source.review_workspace()?;
        let lock=self.source.lock()?;
        let state=self.source.load_locked()?.0;
        ensure!(state==self.snapshot,"reviewed research changed; review again");
        let workspace=review.approve(true,WorkspaceRights::READ_ONLY)?;
        workspace.check_current()?;
        let schedule=self.source.root.join("schedule");
        let fence=if exists(&schedule)?{
            Some(StudyScheduleBinding::open(&schedule)?.relocation_fence()?)
        }else{None};
        self.source.revalidate()?;
        self.validate_bases()?;
        // Windows workspace leases deny delete sharing; another process
        // racing to acquire one after the probe is dropped causes the native
        // no-replace move to fail rather than moving an active workspace.
        #[cfg(windows)] drop(workspace);
        move_whole(&self.source_base,&self.destination_base,&self.snapshot.id,
            self.source.root_id,self.destination_base_id)?;
        // From here never report an ambiguous error as if nothing moved.
        let durable=sync_directory(&self.source_base).and_then(|_|sync_directory(&self.destination_base)).is_ok();
        let verified=(||->Result<()>{
            let next=StudyProject::bind(&self.target(),&self.source.library,self.source.lock_id)?;
            ensure!(next.root_id==self.source.root_id && next.workspace_id==self.source.workspace_id,
                "relocated research physical identity changed");
            ensure!(next.load_locked()?.0==state,"relocated research state changed");
            absent(&self.source.root)?;
            Ok(())
        })().is_ok();
        drop(fence);drop(lock);
        #[cfg(not(windows))] drop(workspace);
        Ok(self.receipt(RelocationState::AtDestination,durable,verified))
    }
}

#[cfg(target_os="linux")]
fn move_whole(from:&Path,to:&Path,id:&str,source:Identity,destination:Identity)->Result<()>{
    use std::os::fd::AsRawFd;
    // Descriptor-relative rename avoids redirecting a reviewed parent path.
    let left=File::open(from)?;let right=File::open(to)?;
    ensure!(file_identity(&right,true)?==destination,"destination parent changed");
    ensure!(path_identity(&from.join(id),true)?==source,"source identity changed");
    let name=std::ffi::CString::new(id)?;
    let mut observed=std::mem::MaybeUninit::<libc::stat>::uninit();
    ensure!(unsafe{libc::fstatat(left.as_raw_fd(),name.as_ptr(),observed.as_mut_ptr(),libc::AT_SYMLINK_NOFOLLOW)}==0,"source missing");
    let observed=unsafe{observed.assume_init()};
    ensure!(source==Identity(observed.st_dev as u64,observed.st_ino as u64)
        && observed.st_mode & libc::S_IFMT == libc::S_IFDIR,"source directory changed");
    let ret=unsafe{libc::renameat2(left.as_raw_fd(),name.as_ptr(),right.as_raw_fd(),name.as_ptr(),libc::RENAME_NOREPLACE)};
    ensure!(ret==0,"atomic no-replace relocation failed");
    Ok(())
}
#[cfg(windows)]
fn move_whole(from:&Path,to:&Path,id:&str,source:Identity,destination:Identity)->Result<()>{
    ensure!(path_identity(&from.join(id),true)?==source &&path_identity(to,true)?==destination,"research location changed");
    publish_atomic(&from.join(id),&to.join(id),false).map_err(|_|anyhow::anyhow!("atomic no-replace relocation failed"))
}
#[cfg(not(any(windows,target_os="linux")))]
fn move_whole(_: &Path,_: &Path,_:&str,_:Identity,_:Identity)->Result<()>{
    bail!("atomic no-replace relocation unavailable on this platform")
}

#[cfg(all(test,target_os="linux"))]
mod tests {
    use super::*;
    use crate::{agent_chat_catalog::{ChatBody,ChatCatalog,ChatProject},study_scheduler::StudyStore};
    struct Fixture { _temp:tempfile::TempDir, project:StudyProject, target:PathBuf }
    impl Fixture {
        fn new()->Result<Self>{
            let temp=tempfile::tempdir_in(std::env::current_dir()?)?;
            let dir=temp.path().canonicalize()?;
            let library=dir.join("lib");litshop_core::Library::open(&library)?;
            let project=StudyProject::create(&dir.join("studies"),&library,"Research","Goal")?;
            let target=dir.join("destination");private_dir(&target)?;
            Ok(Self{_temp:temp,project,target})
        }
    }
    #[test]
    fn complete_directory_moves_and_old_binding_retires()->Result<()>{
        let f=Fixture::new()?;
        let old=f.project.root().to_owned();
        let state=f.project.snapshot()?;
        fs::write(f.project.workspace().join("result.md"),"完整研究")?;
        let schedule=old.join("schedule");private_dir(&schedule)?;
        let store=StudyStore::create(&schedule,"Research","Goal")?;
        let saved=store.snapshot()?;
        let tx=f.project.review_relocation(&f.target)?;
        assert!(tx.commit(true,true).is_err()); // scheduler still resident
        drop(store);
        let lease=f.project.review_workspace()?.approve(true,WorkspaceRights::READ_ONLY)?;
        assert!(tx.commit(true,true).is_err()); // active workspace lease
        drop(lease);
        let mut chat=ChatCatalog::open(&f.target.join("local-chat.sqlite3"))?;
        let id=ChatCatalog::new_id();
        let body=ChatBody{title:"Research".into(),messages:vec![(true,"question".into()),(false,"answer".into())],..Default::default()};
        chat.insert(&id,&ChatProject{id:state.id.clone(),root:old.clone(),generation:1},&body)?;
        assert!(tx.rebind_chats(&mut chat).is_err());
        let ticket=serde_json::to_vec(&tx.recovery_ticket()?)?;
        assert!(!String::from_utf8_lossy(&ticket).contains("destination"));
        let receipt=tx.commit(true,true)?;
        assert!(receipt.durable && receipt.verified);
        assert_eq!(receipt.state,RelocationState::AtDestination);
        assert!(!old.exists());
        let new=f.target.join(&state.id);
        let p=StudyProject::open(&new,&f.project.library)?;
        assert_eq!(p.snapshot()?,state);
        assert_eq!(fs::read_to_string(p.workspace().join("result.md"))?,"完整研究");
        assert!(f.project.snapshot().is_err());assert!(tx.commit(true,true).is_err());
        let lease=p.review_workspace()?.approve(true,WorkspaceRights::READ_ONLY)?;
        assert_eq!(&lease.read(&crate::study_workspace::RelativePath::new("result.md")?,0,1024)?.bytes,"完整研究".as_bytes());
        assert_eq!(StudyStore::open(&new.join("schedule"))?.snapshot()?,saved);
        let recovered=StudyRelocation::recover(serde_json::from_slice(&ticket)?,old.parent().unwrap(),&f.target,&f.project.library)?;
        let presence=chat.hold(&id)?;
        assert!(tx.rebind_chats(&mut chat).is_err());drop(presence);
        assert_eq!(recovered.rebind_chats(&mut chat)?,1);
        assert_eq!(tx.rebind_chats(&mut chat)?,0);
        let row=chat.get(&id)?.unwrap();
        assert_eq!(row.body,body);assert_eq!(row.project.unwrap().root,new);assert_eq!(row.revision,2);
        assert_eq!(tx.inspect()?.state,RelocationState::AtDestination);
        Ok(())
    }
    #[test]
    fn stale_or_unapproved_never_replace_content()->Result<()>{
        let f=Fixture::new()?;
        assert!(f.project.review_relocation(&f.project.library).is_err());
        assert!(f.project.review_relocation(f.project.workspace()).is_err());
        let tx=f.project.review_relocation(&f.target)?;
        assert!(tx.commit(false,true).is_err());assert!(tx.commit(true,false).is_err());
        let target=tx.target();private_dir(&target)?;fs::write(target.join("keep"),b"unrelated")?;
        assert!(tx.commit(true,true).is_err());
        assert_eq!(fs::read(target.join("keep"))?,b"unrelated");
        assert!(f.project.root().exists());assert!(tx.inspect().is_err());Ok(())
    }
}
