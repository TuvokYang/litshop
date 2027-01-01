//! Linux-only pinned private directory and append-only lifecycle journal.
//! No recursive deletion; unknown entries are always retained. All created
//! and removed directory names are fixed or generated owner UUIDs.
use super::quick_assistant_lifecycle::{QuickAssistantState,QuickAssistantPhase};
use anyhow::{ensure,Context,Result};
use std::{ffi::{CString,CStr},fs::{self,File},io::{Read,Write},os::{fd::{AsRawFd,FromRawFd},unix::fs::{MetadataExt,OpenOptionsExt,PermissionsExt}},path::{Path,PathBuf}};
use uuid::Uuid;
const JOURNAL_LIMIT:u64=16*1024;
const RESOLVE_NO_XDEV:u64=0x01;
const RESOLVE_NO_SYMLINKS:u64=0x04;
const RESOLVE_BENEATH:u64=0x08;
#[repr(C)]
struct OpenHow{flags:u64,mode:u64,resolve:u64}
fn cstr(name:&str)->Result<CString>{ensure!(!name.is_empty()&&!name.contains('/')&&name!="."&&name!="..","Invalid private member");Ok(CString::new(name)?)}
fn owned_dir(dir:&File)->Result<()>{
    let m=dir.metadata()?;
    ensure!(m.is_dir()&&m.uid()==unsafe{libc::geteuid()}&&m.permissions().mode()&0o777==0o700,"Quick Assistant private directory must be owner-only");
    Ok(())
}
fn identity(file:&File)->Result<(u64,u64)>{let m=file.metadata()?;Ok((m.dev(),m.ino()))}
fn ordinary_dir(path:&Path)->Result<File>{
    // All existing path components must be ordinary directories, not an
    // alias. Canonical equality and the final nofollow open pin identity.
    ensure!(path.is_absolute()&&path.canonicalize()?==path,"Quick Assistant directory alias");
    for ancestor in path.ancestors(){let m=fs::symlink_metadata(ancestor)?;ensure!(m.is_dir()&&!m.file_type().is_symlink(),"Quick Assistant directory chain changed");}
    let f=fs::OpenOptions::new().read(true).custom_flags(libc::O_DIRECTORY|libc::O_NOFOLLOW|libc::O_CLOEXEC).open(path)?;
    let m=fs::symlink_metadata(path)?;ensure!((m.dev(),m.ino())==identity(&f)?,"Quick Assistant directory identity changed");
    Ok(f)
}
fn open_at(parent:&File,name:&CStr,flags:i32,mode:u32)->Result<File>{
    let how=OpenHow{flags:(flags|libc::O_CLOEXEC|libc::O_NOFOLLOW) as u64,mode:mode as u64,
        resolve:RESOLVE_NO_XDEV|RESOLVE_NO_SYMLINKS|RESOLVE_BENEATH};
    let f=unsafe{libc::syscall(libc::SYS_openat2,parent.as_raw_fd(),name.as_ptr(),&how,std::mem::size_of::<OpenHow>())};
    if f<0{return Err(std::io::Error::last_os_error()).context("Exact Quick Assistant member unavailable")}
    // openat2 returns an owned fd. No fallback if this kernel cannot
    // enforce the mount and symlink constraints.
    Ok(unsafe{File::from_raw_fd(f as i32)})
}
fn open_dir(parent:&File,name:&str)->Result<File>{
    let f=open_at(parent,&cstr(name)?,libc::O_RDONLY|libc::O_DIRECTORY,0)?;
    owned_dir(&f)?;Ok(f)
}
fn create_dir(parent:&File,name:&str)->Result<File>{
    let name=cstr(name)?;
    if unsafe{libc::mkdirat(parent.as_raw_fd(),name.as_ptr(),0o700)}!=0{return Err(std::io::Error::last_os_error()).context("Create-new Quick Assistant directory refused")}
    parent.sync_all()?;
    let f=open_at(parent,&name,libc::O_RDONLY|libc::O_DIRECTORY,0)?;
    owned_dir(&f)?;Ok(f)
}
fn no_overlap(path:&Path,protected:&Path)->Result<()>{
    ensure!(protected.is_absolute()&&!path.starts_with(protected)&&!protected.starts_with(path),"Quick Assistant private root overlaps protected data");
    // A not-yet-created research base has no physical alias. Its current
    // ancestor chain is still verified by the disjoint helper.
    match fs::symlink_metadata(protected){
        Ok(_)=>crate::study_project::validate_disjoint(path,protected),
        Err(e) if e.kind()==std::io::ErrorKind::NotFound=>{
            let existing=path.ancestors().find(|p|p.is_dir()).context("Missing Quick Assistant base ancestor")?;
            crate::study_project::validate_disjoint(protected,existing)
        },
        Err(e)=>Err(e.into()),
    }
}
pub(super) struct RootReview{
    base:PathBuf,base_name:String,parent:File,parent_path:PathBuf,
    parent_identity:(u64,u64),base_identity:Option<(u64,u64)>,
    library:PathBuf,research_base:PathBuf,
}
impl RootReview{
    pub(super) fn prepare(base:&Path,library:&Path,research_base:&Path)->Result<Self>{
        ensure!(base.file_name().and_then(|s|s.to_str())==Some("quick-assistant-transient"),"Fixed Quick Assistant device root required");
        no_overlap(base,library)?;no_overlap(base,research_base)?;
        let parent_path=base.parent().context("Quick Assistant config parent missing")?.to_owned();
        let parent=ordinary_dir(&parent_path)?;let parent_identity=identity(&parent)?;
        let base_name="quick-assistant-transient".to_owned();
        let base_identity=match fs::symlink_metadata(base){
            Ok(_)=>Some(identity(&open_dir(&parent,&base_name)?)?),
            Err(e) if e.kind()==std::io::ErrorKind::NotFound=>None,
            Err(e)=>return Err(e.into()),
        };
        // Probe enforcement even on a prospective missing base, using
        // the held config parent and a generated nonexistent child.
        // ENOSYS/unsupported flags are not an accepted lexical fallback.
        let probe=format!("quick-probe-{}",Uuid::new_v4());
        if let Err(e)=open_at(&parent,&cstr(&probe)?,libc::O_RDONLY|libc::O_DIRECTORY,0){
            ensure!(e.downcast_ref::<std::io::Error>().is_some_and(|e|e.kind()==std::io::ErrorKind::NotFound),"Verified private directory open unavailable");
        }else{anyhow::bail!("Quick Assistant private probe unexpectedly occupied")}
        Ok(Self{base:base.to_owned(),base_name,parent,parent_path,parent_identity,base_identity,library:library.to_owned(),research_base:research_base.to_owned()})
    }
    pub(super) fn create(self,state:&QuickAssistantState)->Result<PrivateRoot>{
        ensure!(state.valid()&&state.phase==QuickAssistantPhase::Created,"Invalid private root state");
        ensure!(identity(&ordinary_dir(&self.parent_path)?)?==self.parent_identity&&identity(&self.parent)?==self.parent_identity,"Quick Assistant config parent replaced");
        no_overlap(&self.base,&self.library)?;no_overlap(&self.base,&self.research_base)?;
        let base=if let Some(expected)=self.base_identity{
            let dir=open_dir(&self.parent,&self.base_name)?;ensure!(identity(&dir)?==expected,"Quick Assistant private base replaced");dir
        }else{create_dir(&self.parent,&self.base_name)?};
        let base_id=identity(&base)?;
        ensure!(identity(&ordinary_dir(&self.base)?)?==base_id,"Quick Assistant base changed after creation");
        // Persist the pending marker before creating any temporary member.
        // A crash can leave Created/partial state, never a claim of cleanup.
        let journal_name=format!("lease-{}.jsonl",state.lease_id);
        let mut journal=open_at(&base,&cstr(&journal_name)?,libc::O_WRONLY|libc::O_CREAT|libc::O_EXCL|libc::O_APPEND,0o600)?;
        journal.try_lock().context("Quick Assistant journal already held")?;
        append_record(&mut journal,state)?;base.sync_all()?;
        let session_name=state.lease_id.to_string();
        let session=create_dir(&base,&session_name)?;
        let workspace=create_dir(&session,"workspace")?;
        let tmp=create_dir(&workspace,"tmp")?;
        let path=self.base.join(&session_name).join("workspace");
        ensure!(identity(&ordinary_dir(&path)?)?==identity(&workspace)?,"Quick Assistant workspace changed after creation");
        let journal_id=identity(&journal)?;
        Ok(PrivateRoot{base_path:self.base,base,base_id,session_name,session,workspace,tmp,path,journal,journal_id,journal_name,last:state.clone(),
            removed_tmp:false,removed_workspace:false,removed_session:false})
    }
}
fn append_record(file:&mut File,state:&QuickAssistantState)->Result<()>{
    ensure!(state.valid(),"Invalid Quick Assistant journal record");
    let m=file.metadata()?;ensure!(m.is_file()&&m.nlink()==1&&m.uid()==unsafe{libc::geteuid()}&&m.permissions().mode()&0o777==0o600,"Quick Assistant journal identity changed");
    let mut bytes=serde_json::to_vec(state)?;bytes.push(b'\n');
    ensure!(m.len().saturating_add(bytes.len() as u64)<=JOURNAL_LIMIT,"Quick Assistant journal limit");
    file.write_all(&bytes)?;file.sync_all()?;Ok(())
}
pub(super) struct PrivateRoot{
    base_path:PathBuf,base:File,base_id:(u64,u64),session_name:String,session:File,workspace:File,tmp:File,path:PathBuf,
    journal:File,journal_id:(u64,u64),journal_name:String,last:QuickAssistantState,
    removed_tmp:bool,removed_workspace:bool,removed_session:bool,
}
impl PrivateRoot{
    pub(super) fn workspace(&self)->&Path{&self.path}
    fn verify_base(&self)->Result<()>{
        ensure!(identity(&ordinary_dir(&self.base_path)?)?==self.base_id&&identity(&self.base)?==self.base_id,"Quick Assistant base changed");
        owned_dir(&self.base)?;
        let named=open_at(&self.base,&cstr(&self.journal_name)?,libc::O_RDONLY,0)?;
        ensure!(identity(&named)?==self.journal_id&&identity(&self.journal)?==self.journal_id,"Quick Assistant journal replaced");
        Ok(())
    }
    pub(super) fn append(&mut self,state:&QuickAssistantState)->Result<()>{
        self.verify_base()?;ensure!(state.follows(&self.last),"Invalid Quick Assistant journal transition");
        append_record(&mut self.journal,state)?;
        self.verify_base()?;self.last=state.clone();Ok(())
    }
    fn verify_member(parent:&File,name:&str,held:&File)->Result<()>{
        ensure!(identity(&open_dir(parent,name)?)?==identity(held)?,"Quick Assistant directory replaced");
        Ok(())
    }
    pub(super) fn verify_current(&self)->Result<()>{
        self.verify_base()?;Self::verify_member(&self.base,&self.session_name,&self.session)?;
        Self::verify_member(&self.session,"workspace",&self.workspace)?;Self::verify_member(&self.workspace,"tmp",&self.tmp)?;
        ensure!(identity(&ordinary_dir(&self.path)?)?==identity(&self.workspace)?,"Quick Assistant workspace changed");Ok(())
    }
    fn artifact_parent(&self,path:&str)->Result<(File,CString)>{
        let mut members=path.split('/').collect::<Vec<_>>();
        let name=members.pop().context("Empty Quick Assistant artifact path")?;
        ensure!(members.len()<=32,"Quick Assistant artifact path too deep");
        let mut parent=self.workspace.try_clone()?;
        for component in members{
            let next=open_at(&parent,&cstr(component)?,libc::O_RDONLY|libc::O_DIRECTORY,0)?;
            let m=next.metadata()?;ensure!(m.is_dir()&&m.uid()==unsafe{libc::geteuid()},"Foreign Quick Assistant artifact directory");
            parent=next;
        }
        Ok((parent,cstr(name)?))
    }
    /// Exact selected regular file under the reaped workspace. O_PATH
    /// pins the original inode before opening it for data, avoiding an
    /// accidental open of a replaced FIFO/device. No symlinks or mounts.
    pub(super) fn read_candidate(&self,path:&str,max_bytes:usize)->Result<super::quick_assistant_lifecycle::QuickArtifactCandidate>{
        ensure!((1..=16*1024*1024).contains(&max_bytes),"Quick Assistant artifact byte limit");
        self.verify_current()?;
        let (parent,leaf)=self.artifact_parent(path)?;
        let pinned=open_at(&parent,&leaf,libc::O_PATH,0)?;
        let candidate=read_pinned_artifact(&pinned,max_bytes)?;
        let (named_parent,named_leaf)=self.artifact_parent(path)?;
        ensure!(identity(&parent)?==identity(&named_parent)?
            &&artifact_stamp(&open_at(&named_parent,&named_leaf,libc::O_PATH,0)?,max_bytes)?==candidate.identity,
            "Quick Assistant artifact name changed");
        self.verify_current()?;Ok(candidate)
    }
    /// Only an actual verified durable archive receipt may reach this
    /// member retire path. Quarantine a single exact selected entry with
    /// no replacement; check the moved inode AND complete bytes before
    /// deleting. On any ambiguity keep the quarantined entry for review.
    /// No recursive deletion or arbitrary path authority.
    pub(super) fn retire_artifact(&mut self,path:&str,expected_identity:&str,expected_bytes:u64,expected_sha:&str,verify_archive:impl Fn()->Result<()>)->Result<()>{
        use sha2::{Digest,Sha256};
        const MAX:usize=16*1024*1024;
        ensure!(self.last.phase==QuickAssistantPhase::CleanupPending,"Quick Assistant archive not settled");
        self.verify_current()?;verify_archive()?;
        let (parent,leaf)=self.artifact_parent(path)?;
        let pinned=open_at(&parent,&leaf,libc::O_PATH,0)?;
        let before=read_pinned_artifact(&pinned,MAX)?;
        let digest=|bytes:&[u8]|format!("{:x}",Sha256::digest(bytes));
        ensure!(before.identity==expected_identity&&before.bytes.len() as u64==expected_bytes&&digest(&before.bytes)==expected_sha,"Archived Quick Assistant source changed");
        let (current_parent,current_leaf)=self.artifact_parent(path)?;
        ensure!(identity(&parent)?==identity(&current_parent)?&&artifact_stamp(&open_at(&current_parent,&current_leaf,libc::O_PATH,0)?,MAX)?==before.identity,"Quick Assistant selected name changed");
        verify_archive()?;self.verify_current()?;
        let quarantine_name=format!("retiring-{}",Uuid::new_v4());
        let quarantine=create_dir(&self.session,&quarantine_name)?;
        let member=cstr("member")?;
        let (release_parent,release_leaf)=self.artifact_parent(path)?;
        ensure!(identity(&release_parent)?==identity(&parent)?
            &&artifact_stamp(&open_at(&release_parent,&release_leaf,libc::O_PATH,0)?,MAX)?==before.identity,
            "Quick Assistant selected source changed before retirement");
        // Atomic move only within the reviewed private physical filesystem;
        // if a same-owner replacement won the race, the moved inode will
        // differ below. Leave it quarantined, never unlink that replacement.
        if unsafe{libc::syscall(libc::SYS_renameat2,release_parent.as_raw_fd(),release_leaf.as_ptr(),quarantine.as_raw_fd(),member.as_ptr(),1u32)}!=0{
            let error=std::io::Error::last_os_error();
            // Remove only an actually empty allocated quarantine if the
            // rename did not commit, never any contents.
            if Self::verify_member(&self.session,&quarantine_name,&quarantine).is_ok()&&only_names(&quarantine,&[]).unwrap_or(false){let _=remove_dir(&self.session,&quarantine_name);}
            return Err(error).context("Quick Assistant artifact retirement move refused")
        }
        quarantine.sync_all()?;parent.sync_all()?;self.session.sync_all()?;
        let moved=open_at(&quarantine,&member,libc::O_PATH,0)?;
        ensure!(identity(&moved)?==identity(&pinned)?,"Quick Assistant artifact retirement uncertain; quarantined member retained");
        let after=read_pinned_artifact(&moved,MAX)?;
        // rename may change ctime; compare retained physical inode, size,
        // full bytes and the already committed content SHA.
        ensure!(after.bytes.len() as u64==expected_bytes&&digest(&after.bytes)==expected_sha&&after.bytes==before.bytes,
            "Quick Assistant artifact retirement uncertain; quarantined member retained");
        verify_archive()?;self.verify_current()?;Self::verify_member(&self.session,&quarantine_name,&quarantine)?;
        ensure!(artifact_stamp(&open_at(&quarantine,&member,libc::O_PATH,0)?,MAX)?==after.identity,"Quick Assistant quarantined name changed");
        // Same-user external races after this last check cannot be made a
        // general OS sandbox. The direct actor has been joined; only this
        // new private quarantined file name is eligible for unlink.
        if unsafe{libc::unlinkat(quarantine.as_raw_fd(),member.as_ptr(),0)}!=0{return Err(std::io::Error::last_os_error()).context("Quick Assistant quarantined artifact unlink failed")}
        quarantine.sync_all()?;
        Self::verify_member(&self.session,&quarantine_name,&quarantine)?;
        ensure!(only_names(&quarantine,&[])?&&remove_dir(&self.session,&quarantine_name)?,"Quick Assistant quarantine not empty; retained");
        self.session.sync_all()?;self.verify_current()?;Ok(())
    }
    /// Refuse even a single unclassified entry, including a symlink,
    /// mount point, arbitrary empty directory, or partially archived file.
    /// Only the three actual host-created fixed dirs may be removed.
    pub(super) fn remove_empty_tree(&mut self)->Result<bool>{
        ensure!(self.last.phase==QuickAssistantPhase::CleanupPending,"Quick Assistant archive not settled");
        self.verify_base()?;
        if self.removed_session{return Ok(true)}
        Self::verify_member(&self.base,&self.session_name,&self.session)?;
        if !self.removed_workspace{
            Self::verify_member(&self.session,"workspace",&self.workspace)?;
            if !self.removed_tmp{
                Self::verify_member(&self.workspace,"tmp",&self.tmp)?;
                // Preflight all three directories before deleting anything.
                // readdir reads the pinned descriptors below, not paths.
                if !only_names(&self.session,&["workspace"])?||!only_names(&self.workspace,&["tmp"])?||!only_names(&self.tmp,&[])?{return Ok(false)}
                if !remove_dir(&self.workspace,"tmp")?{return Ok(false)}
                self.removed_tmp=true;self.workspace.sync_all()?;
            }
            if !only_names(&self.workspace,&[])?||!only_names(&self.session,&["workspace"])?{return Ok(false)}
            Self::verify_member(&self.session,"workspace",&self.workspace)?;
            if !remove_dir(&self.session,"workspace")?{return Ok(false)}
            self.removed_workspace=true;self.session.sync_all()?;
        }
        if !only_names(&self.session,&[])?{return Ok(false)}
        Self::verify_member(&self.base,&self.session_name,&self.session)?;
        if !remove_dir(&self.base,&self.session_name)?{return Ok(false)}
        self.removed_session=true;self.base.sync_all()?;self.verify_base()?;Ok(true)
    }
}
fn read_pinned_artifact(pinned:&File,max_bytes:usize)->Result<super::quick_assistant_lifecycle::QuickArtifactCandidate>{
    let stamp=artifact_stamp(pinned,max_bytes)?;
    let mut file=File::open(format!("/proc/self/fd/{}",pinned.as_raw_fd()))?;
    ensure!(artifact_stamp(&file,max_bytes)?==stamp,"Quick Assistant artifact identity changed");
    let mut bytes=Vec::new();Read::by_ref(&mut file).take((max_bytes+1) as u64).read_to_end(&mut bytes)?;
    ensure!(bytes.len()<=max_bytes&&bytes.len() as u64==file.metadata()?.len()&&artifact_stamp(&file,max_bytes)?==stamp,"Quick Assistant artifact changed while read");
    Ok(super::quick_assistant_lifecycle::QuickArtifactCandidate{bytes,identity:stamp})
}
fn artifact_stamp(file:&File,max_bytes:usize)->Result<String>{
    let m=file.metadata()?;
    ensure!(m.is_file()&&!m.file_type().is_symlink()&&m.nlink()==1&&m.uid()==unsafe{libc::geteuid()}&&m.len()<=max_bytes as u64,"Invalid Quick Assistant artifact member");
    Ok(format!("{:016x}:{:016x}:{}:{}:{}:{}:{}",m.dev(),m.ino(),m.len(),m.mtime(),m.mtime_nsec(),m.ctime(),m.ctime_nsec()))
}
fn remove_dir(parent:&File,name:&str)->Result<bool>{
    let name=cstr(name)?;
    if unsafe{libc::unlinkat(parent.as_raw_fd(),name.as_ptr(),libc::AT_REMOVEDIR)}==0{return Ok(true)}
    let e=std::io::Error::last_os_error();
    if matches!(e.raw_os_error(),Some(libc::ENOTEMPTY)|Some(libc::EEXIST)){return Ok(false)}
    Err(e).context("Quick Assistant empty-member cleanup refused")
}
/// Linux directory stream from a newly opened "." descriptor with independent
/// cursor. No attacker-controlled name is passed to open/unlink here.
fn only_names(dir:&File,expected:&[&str])->Result<bool>{
    let dot=CString::new(".")?;
    let fd=unsafe{libc::openat(dir.as_raw_fd(),dot.as_ptr(),libc::O_RDONLY|libc::O_DIRECTORY|libc::O_NOFOLLOW|libc::O_CLOEXEC)};
    if fd<0{return Err(std::io::Error::last_os_error().into())}
    let stream=unsafe{libc::fdopendir(fd)};
    if stream.is_null(){unsafe{libc::close(fd)};return Err(std::io::Error::last_os_error().into())}
    struct Guard(*mut libc::DIR);
    impl Drop for Guard{fn drop(&mut self){unsafe{libc::closedir(self.0)};}}
    let _guard=Guard(stream);
    let mut seen=std::collections::BTreeSet::new();
    loop{
        unsafe{*libc::__errno_location()=0;}
        let entry=unsafe{libc::readdir(stream)};
        if entry.is_null(){let errno=unsafe{*libc::__errno_location()};if errno!=0{return Err(std::io::Error::from_raw_os_error(errno).into())}break}
        let name=unsafe{CStr::from_ptr((*entry).d_name.as_ptr())}.to_bytes();
        if name==b"."||name==b".."{continue}
        let Some(expected)=expected.iter().find(|e|e.as_bytes()==name)else{return Ok(false)};
        if !seen.insert(*expected){return Ok(false)}
    }
    Ok(seen.len()==expected.len())
}
pub(super) fn inspect(base:&Path,lease_id:Uuid)->Result<QuickAssistantState>{
    ensure!(lease_id.get_version_num()==4&&base.file_name().and_then(|v|v.to_str())==Some("quick-assistant-transient"),"Invalid Quick Assistant journal identity");
    let dir=ordinary_dir(base)?;owned_dir(&dir)?;
    inspect_at(&dir,lease_id)
}
fn inspect_at(dir:&File,lease_id:Uuid)->Result<QuickAssistantState>{
    let mut f=open_at(dir,&cstr(&format!("lease-{lease_id}.jsonl"))?,libc::O_RDONLY,0)?;
    let m=f.metadata()?;ensure!(m.is_file()&&m.nlink()==1&&m.uid()==unsafe{libc::geteuid()}&&m.permissions().mode()&0o777==0o600&&m.len()<=JOURNAL_LIMIT,"Invalid Quick Assistant journal");
    let mut bytes=Vec::new();Read::by_ref(&mut f).take(JOURNAL_LIMIT+1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64<=JOURNAL_LIMIT&&bytes.ends_with(b"\n"),"Incomplete Quick Assistant journal");
    let mut prior:Option<QuickAssistantState>=None;
    for line in bytes.split_inclusive(|b|*b==b'\n'){
        let state:QuickAssistantState=serde_json::from_slice(line)?;
        ensure!(state.valid()&&state.lease_id==lease_id&&if let Some(p)=&prior{state.follows(p)}else{state.phase==QuickAssistantPhase::Created},"Invalid Quick Assistant journal sequence");
        prior=Some(state);
    }
    prior.context("Empty Quick Assistant journal")
}

pub(super) fn inspect_pending(base:&Path)->Result<Vec<QuickAssistantState>>{
    match fs::symlink_metadata(base){Err(e) if e.kind()==std::io::ErrorKind::NotFound=>return Ok(vec![]),Err(e)=>return Err(e.into()),_=>{}}
    let dir=ordinary_dir(base)?;owned_dir(&dir)?;
    let start=identity(&dir)?;
    let mut pending=Vec::new();
    for (index,entry) in fs::read_dir(base)?.enumerate(){
        ensure!(index<4096,"Quick Assistant recovery directory exceeds observation bound");
        let name=entry?.file_name();
        let Some(name)=name.to_str()else{continue};
        let Some(id)=name.strip_prefix("lease-").and_then(|v|v.strip_suffix(".jsonl"))else{continue};
        let raw=id;let id=Uuid::parse_str(raw).context("Unrecognized Quick Assistant recovery marker")?;
        ensure!(id.get_version_num()==4&&id.to_string()==raw,"Unrecognized Quick Assistant recovery marker");
        let state=inspect_at(&dir,id)?;
        if state.phase!=QuickAssistantPhase::Cleaned{
            ensure!(pending.len()<256,"Quick Assistant pending inspection exceeds bound");
            pending.push(state)
        }
    }
    ensure!(identity(&ordinary_dir(base)?)?==start,"Quick Assistant recovery root changed");
    pending.sort_by_key(|s|s.lease_id);Ok(pending)
}

#[cfg(test)]mod tests{
    use super::*;
    fn fixture()->Result<(tempfile::TempDir,PathBuf,PathBuf,PathBuf)>{
        let tmp=tempfile::tempdir()?;let base=tmp.path().join("device").join("quick-assistant-transient");
        fs::create_dir(base.parent().unwrap())?;
        let lib=tmp.path().join("library");let study=tmp.path().join("studies");
        fs::create_dir(&lib)?;fs::create_dir(&study)?;
        Ok((tmp,base,lib,study))
    }
    fn settle(root:&mut PrivateRoot,state:&mut QuickAssistantState)->Result<()>{
        for phase in [QuickAssistantPhase::Stopping,QuickAssistantPhase::ArchivePending,QuickAssistantPhase::CleanupPending]{
            state.phase=phase;if phase==QuickAssistantPhase::CleanupPending{state.archive_revision=Some(1);}root.append(state)?;
        }
        Ok(())
    }
    #[test]fn private_root_cleanup_only_exact_empty_owned_members_and_restart_state()->Result<()>{
        let (_tmp,base,lib,study)=fixture()?;
        fs::write(lib.join("keep"),b"library")?;fs::write(study.join("keep"),b"study")?;
        let mut state=QuickAssistantState::new(Uuid::new_v4());
        let mut root=RootReview::prepare(&base,&lib,&study)?.create(&state)?;
        let other_state=QuickAssistantState::new(Uuid::new_v4());
        let other=RootReview::prepare(&base,&lib,&study)?.create(&other_state)?;
        assert!(!root.remove_empty_tree().is_ok()); // no finalized archive
        settle(&mut root,&mut state)?;
        fs::write(root.workspace().join("tmp").join("unclassified-result"),b"result")?;
        assert!(!root.remove_empty_tree()?);assert!(root.workspace().join("tmp/unclassified-result").is_file());
        assert_eq!(inspect(&base,state.lease_id)?.phase,QuickAssistantPhase::CleanupPending);
        // Explicit external fixture deletion stands in for a later exact
        // owner artifact action. The production cleanup never does this.
        fs::remove_file(root.workspace().join("tmp/unclassified-result"))?;
        assert!(root.remove_empty_tree()?);
        state.phase=QuickAssistantPhase::Cleaned;root.append(&state)?;
        assert_eq!(inspect(&base,state.lease_id)?.phase,QuickAssistantPhase::Cleaned);
        assert_eq!(inspect_pending(&base)?.iter().map(|s|s.lease_id).collect::<Vec<_>>(),vec![other_state.lease_id]);
        assert!(!root.workspace().exists()&&other.workspace().exists());
        assert_eq!(fs::read(lib.join("keep"))?,b"library");assert_eq!(fs::read(study.join("keep"))?,b"study");
        Ok(())
    }
    #[test]fn replaced_root_and_symlink_are_not_removed()->Result<()>{
        let (_tmp,base,lib,study)=fixture()?;
        let mut state=QuickAssistantState::new(Uuid::new_v4());
        let mut root=RootReview::prepare(&base,&lib,&study)?.create(&state)?;
        settle(&mut root,&mut state)?;
        fs::write(study.join("keep"),b"protected")?;
        std::os::unix::fs::symlink(&study,root.workspace().join("tmp/escape"))?;
        assert!(!root.remove_empty_tree()?);assert!(root.workspace().join("tmp/escape").exists());
        let old=root.workspace().parent().unwrap().with_extension("held");
        fs::rename(root.workspace().parent().unwrap(),&old)?;
        fs::create_dir(root.workspace().parent().unwrap())?;
        assert!(root.remove_empty_tree().is_err());
        assert_eq!(fs::read(study.join("keep"))?,b"protected");
        assert_eq!(inspect(&base,state.lease_id)?.phase,QuickAssistantPhase::CleanupPending);
        Ok(())
    }
}
