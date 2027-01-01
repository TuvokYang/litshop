//! macOS APFS fixed private empty-directory cleanup candidate, held pending
//! native platform acceptance; no process sandbox or artifact deletion.
//! No recursive deletion; unknown entries are always retained. All created
//! and removed directory names are fixed or generated owner UUIDs.
use super::quick_assistant_lifecycle::{QuickAssistantState,QuickAssistantPhase};
use anyhow::{ensure,Context,Result};
use std::{ffi::{CString,CStr},fs::{self,File},io::{Read,Write},os::{fd::{AsRawFd,FromRawFd},unix::fs::{MetadataExt,OpenOptionsExt,PermissionsExt}},path::{Path,PathBuf}};
use uuid::Uuid;
const JOURNAL_LIMIT:u64=16*1024;
// Darwin sys/acl.h (Apple Libc): ACL_TYPE_EXTENDED = 0x100.
// A positive owner-only ACL is installed on new empty members and compared
// through the native ACL representation. NULL/ENOENT is never interpreted
// as proof of absence on an existing object.
const ACL_TYPE_EXTENDED:i32=0x100;
type Acl=*mut std::ffi::c_void;
extern "C"{
    fn mbr_uid_to_uuid(uid:libc::uid_t,uuid:*mut u8)->i32;
    fn acl_from_text(text:*const libc::c_char)->Acl;
    fn acl_get_fd_np(fd:libc::c_int,kind:libc::c_int)->Acl;
    fn acl_set_fd_np(fd:libc::c_int,acl:Acl,kind:libc::c_int)->libc::c_int;
    fn acl_size(acl:Acl)->libc::ssize_t;
    fn acl_copy_ext(buf:*mut std::ffi::c_void,acl:Acl,size:libc::ssize_t)->libc::ssize_t;
    fn acl_free(value:*mut std::ffi::c_void)->libc::c_int;
}
struct OwnedAcl(Acl);
impl Drop for OwnedAcl{fn drop(&mut self){if !self.0.is_null(){unsafe{acl_free(self.0)};}}}
fn expected_acl()->Result<OwnedAcl>{
    let mut id=[0u8;16];
    ensure!(unsafe{mbr_uid_to_uuid(libc::geteuid(),id.as_mut_ptr())}==0&&id!=[0;16],"Quick Assistant current owner UUID unavailable");
    let text=CString::new(format!("!#acl 1 no_inherit\nuser:{}:::allow:read,write,execute,delete,append,delete_child,readattr,writeattr,readextattr,writeextattr,readsecurity,writesecurity,synchronize\n",Uuid::from_bytes(id)))?;
    let acl=unsafe{acl_from_text(text.as_ptr())};ensure!(!acl.is_null(),"Quick Assistant private ACL unavailable");
    Ok(OwnedAcl(acl))
}
fn acl_bytes(acl:&OwnedAcl)->Result<Vec<u8>>{
    let size=unsafe{acl_size(acl.0)};
    ensure!((1..=4096).contains(&size),"Unexpected Quick Assistant ACL size");
    let mut bytes=vec![0;size as usize];
    ensure!(unsafe{acl_copy_ext(bytes.as_mut_ptr().cast(),acl.0,size)}==size,"Quick Assistant ACL representation unavailable");
    Ok(bytes)
}
fn verify_acl(file:&File)->Result<()>{
    let raw=unsafe{acl_get_fd_np(file.as_raw_fd(),ACL_TYPE_EXTENDED)};
    ensure!(!raw.is_null(),"No positive Quick Assistant private ACL witness");
    let current=OwnedAcl(raw);
    ensure!(acl_bytes(&current)?==acl_bytes(&expected_acl()?)?,"Quick Assistant ACL differs from explicit owner-only ACL");
    Ok(())
}
fn set_new_acl(file:&File)->Result<()>{
    let expected=expected_acl()?;
    ensure!(unsafe{acl_set_fd_np(file.as_raw_fd(),expected.0,ACL_TYPE_EXTENDED)}==0,"Could not establish Quick Assistant owner-only ACL");
    verify_acl(file)
}
fn no_xattrs(file:&File)->Result<()>{
    // Resource forks/unknown named metadata are not a captured artifact;
    // never dispose them merely because the data-fork directory looks empty.
    let n=unsafe{libc::flistxattr(file.as_raw_fd(),std::ptr::null_mut(),0,0)};
    ensure!(n==0,"Quick Assistant extended metadata present or unverified");
    Ok(())
}
fn mount_identity(file:&File)->Result<(u64,Vec<u8>,Vec<u8>)>{
    let mut stat=std::mem::MaybeUninit::<libc::statfs>::zeroed();
    ensure!(unsafe{libc::fstatfs(file.as_raw_fd(),stat.as_mut_ptr())}==0,"Quick Assistant APFS mount inspection unavailable");
    let stat=unsafe{stat.assume_init()};
    ensure!(stat.f_flags&libc::MNT_LOCAL as u32!=0&&stat.f_flags&libc::MNT_RDONLY as u32==0,"Quick Assistant requires writable local APFS");
    let bounded=|v:&[libc::c_char]| -> Result<Vec<u8>> { let n=v.iter().position(|c|*c==0).context("Missing bounded mount-name terminator")?; Ok(v[..n].iter().map(|c|*c as u8).collect()) }; 
    let kind=bounded(&stat.f_fstypename)?;
    ensure!(kind==b"apfs","Quick Assistant macOS backend requires APFS");
    let id=unsafe{std::slice::from_raw_parts((&stat.f_fsid as *const libc::fsid_t).cast::<u8>(),std::mem::size_of::<libc::fsid_t>())}.to_vec();
    let mounted=bounded(&stat.f_mntonname)?;
    Ok((file.metadata()?.dev(),id,mounted))
}
fn cstr(name:&str)->Result<CString>{ensure!(!name.is_empty()&&!name.contains('/')&&name!="."&&name!="..","Invalid private member");Ok(CString::new(name)?)}
fn owned_dir(dir:&File)->Result<()>{
    let m=dir.metadata()?;
    ensure!(m.is_dir()&&m.uid()==unsafe{libc::geteuid()}&&m.permissions().mode()&0o777==0o700,"Quick Assistant private directory must be owner-only");
    verify_acl(dir)?;no_xattrs(dir)?;mount_identity(dir)?;Ok(())
}
fn identity(file:&File)->Result<(u64,u64)>{let m=file.metadata()?;Ok((m.dev(),m.ino()))}
fn ordinary_dir(path:&Path)->Result<File>{
    // All existing path components must be ordinary directories, not an
    // alias. Canonical equality and the final nofollow open pin identity.
    ensure!(path.is_absolute()&&path.canonicalize()?==path,"Quick Assistant directory alias");
    for ancestor in path.ancestors(){let m=fs::symlink_metadata(ancestor)?;ensure!(m.is_dir()&&!m.file_type().is_symlink(),"Quick Assistant directory chain changed");}
    let f=fs::OpenOptions::new().read(true).custom_flags(libc::O_DIRECTORY|libc::O_NOFOLLOW|libc::O_NOFOLLOW_ANY|libc::O_CLOEXEC).open(path)?;
    let m=fs::symlink_metadata(path)?;ensure!((m.dev(),m.ino())==identity(&f)?,"Quick Assistant directory identity changed");
    Ok(f)
}
fn open_at(parent:&File,name:&CStr,flags:i32,mode:u32)->Result<File>{
    // One component beneath an already held exact directory. Actual
    // Darwin no-follow-any support is probed; no weaker fallback.
    let f=unsafe{libc::openat(parent.as_raw_fd(),name.as_ptr(),flags|libc::O_CLOEXEC|libc::O_NOFOLLOW|libc::O_NOFOLLOW_ANY,mode as libc::c_uint)};
    if f<0{return Err(std::io::Error::last_os_error()).context("Exact Quick Assistant member unavailable")}
    let file=unsafe{File::from_raw_fd(f)};
    ensure!(mount_identity(parent)?==mount_identity(&file)?,"Quick Assistant APFS mount boundary changed");
    Ok(file)
}
fn open_dir(parent:&File,name:&str)->Result<File>{
    let f=open_at(parent,&cstr(name)?,libc::O_RDONLY|libc::O_DIRECTORY,0)?;
    owned_dir(&f)?;Ok(f)
}
fn create_dir(parent:&File,name:&str)->Result<File>{
    let name=cstr(name)?;
    if unsafe{libc::mkdirat(parent.as_raw_fd(),name.as_ptr(),0o700)}!=0{return Err(std::io::Error::last_os_error()).context("Create-new Quick Assistant directory refused")}
    let f=open_at(parent,&name,libc::O_RDONLY|libc::O_DIRECTORY,0)?;
    let m=f.metadata()?;ensure!(m.is_dir()&&m.uid()==unsafe{libc::geteuid()}&&m.permissions().mode()&0o777==0o700,"New Quick Assistant directory changed");
    set_new_acl(&f)?;owned_dir(&f)?;ensure!(only_names(&f,&[])? ,"New Quick Assistant directory not empty");
    parent.sync_all()?;f.sync_all()?;Ok(f)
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
        let parent=ordinary_dir(&parent_path)?;owned_dir(&parent)?;let parent_identity=identity(&parent)?;
        let base_name="quick-assistant-transient".to_owned();
        let base_identity=match fs::symlink_metadata(base){
            Ok(_)=>Some(identity(&open_dir(&parent,&base_name)?)?),
            Err(e) if e.kind()==std::io::ErrorKind::NotFound=>None,
            Err(e)=>return Err(e.into()),
        };
        // Probe exact single-component O_NOFOLLOW_ANY on the held parent.
        // Unsupported flags are not an accepted lexical fallback.
        let probe=format!("quick-probe-{}",Uuid::new_v4());
        if let Err(e)=open_at(&parent,&cstr(&probe)?,libc::O_RDONLY|libc::O_DIRECTORY,0){
            ensure!(e.downcast_ref::<std::io::Error>().is_some_and(|e|e.kind()==std::io::ErrorKind::NotFound),"Verified private directory open unavailable");
        }else{anyhow::bail!("Quick Assistant private probe unexpectedly occupied")}
        Ok(Self{base:base.to_owned(),base_name,parent,parent_path,parent_identity,base_identity,library:library.to_owned(),research_base:research_base.to_owned()})
    }
    pub(super) fn create(self,state:&QuickAssistantState)->Result<PrivateRoot>{
        ensure!(state.valid()&&state.phase==QuickAssistantPhase::Created,"Invalid private root state");
        ensure!(identity(&ordinary_dir(&self.parent_path)?)?==self.parent_identity&&identity(&self.parent)?==self.parent_identity,"Quick Assistant config parent replaced");owned_dir(&self.parent)?;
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
        set_new_acl(&journal)?;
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
    verify_acl(file)?;no_xattrs(file)?;
    let mut bytes=serde_json::to_vec(state)?;bytes.push(b'\n');
    ensure!(m.len().saturating_add(bytes.len() as u64)<=JOURNAL_LIMIT,"Quick Assistant journal limit");
    file.write_all(&bytes)?;file.sync_all()?;
    ensure!(unsafe{libc::fcntl(file.as_raw_fd(),libc::F_FULLFSYNC)}==0,"Quick Assistant journal full sync unavailable");Ok(())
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
        verify_acl(&named)?;verify_acl(&self.journal)?;no_xattrs(&named)?;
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
    /// Darwin has no proved equivalent of the Linux O_PATH regular-file
    /// descriptor + exact data re-open/metadata-fork witness in this port.
    /// Do not read/seal/retire a generated member speculatively.
    pub(super) fn read_candidate(&self,_:&str,_:usize)->Result<super::quick_assistant_lifecycle::QuickArtifactCandidate>{
        anyhow::bail!("Verified macOS artifact data/fork witness unavailable")
    }
    pub(super) fn retire_artifact(&mut self,_:&str,_:&str,_:u64,_:&str,_:impl Fn()->Result<()>)->Result<()>{
        anyhow::bail!("Verified macOS artifact retirement unavailable; retain unclassified member")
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
                if !remove_dir(&self.workspace,"tmp",&self.tmp)?{return Ok(false)}
                self.removed_tmp=true;self.workspace.sync_all()?;
            }
            if !only_names(&self.workspace,&[])?||!only_names(&self.session,&["workspace"])?{return Ok(false)}
            Self::verify_member(&self.session,"workspace",&self.workspace)?;
            if !remove_dir(&self.session,"workspace",&self.workspace)?{return Ok(false)}
            self.removed_workspace=true;self.session.sync_all()?;
        }
        if !only_names(&self.session,&[])?{return Ok(false)}
        Self::verify_member(&self.base,&self.session_name,&self.session)?;
        if !remove_dir(&self.base,&self.session_name,&self.session)?{return Ok(false)}
        self.removed_session=true;self.base.sync_all()?;self.verify_base()?;Ok(true)
    }
}
fn remove_dir(parent:&File,name:&str,held:&File)->Result<bool>{
    ensure!(identity(&open_dir(parent,name)?)?==identity(held)?,"Quick Assistant fixed member changed before cleanup");
    if !only_names(held,&[])?{return Ok(false)}
    let name=cstr(name)?;
    if unsafe{libc::unlinkat(parent.as_raw_fd(),name.as_ptr(),libc::AT_REMOVEDIR)}==0{
        // A successful syscall alone is not identity evidence. Same-UID
        // hostile mutation cannot be excluded by a Darwin directory fd.
        // Verify held inode is actually unlinked and fixed name is vacant;
        // otherwise retain an uncertain journal (no automatic recovery).
        ensure!(held.metadata()?.nlink()==0,"Quick Assistant held directory removal unconfirmed");
        let mut st=std::mem::MaybeUninit::<libc::stat>::zeroed();
        let result=unsafe{libc::fstatat(parent.as_raw_fd(),name.as_ptr(),st.as_mut_ptr(),libc::AT_SYMLINK_NOFOLLOW)};
        ensure!(result!=0&&std::io::Error::last_os_error().kind()==std::io::ErrorKind::NotFound,"Quick Assistant directory name still occupied after removal");
        return Ok(true)
    }
    let e=std::io::Error::last_os_error();
    if matches!(e.raw_os_error(),Some(libc::ENOTEMPTY)|Some(libc::EEXIST)){return Ok(false)}
    Err(e).context("Quick Assistant empty-member cleanup refused")
}
/// Darwin directory stream from a newly opened "." descriptor with independent
/// cursor. No attacker-controlled name is passed to open/unlink here.
fn only_names(dir:&File,expected:&[&str])->Result<bool>{
    owned_dir(dir)?;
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
        unsafe{*libc::__error()=0;}
        let entry=unsafe{libc::readdir(stream)};
        if entry.is_null(){let errno=unsafe{*libc::__error()};if errno!=0{return Err(std::io::Error::from_raw_os_error(errno).into())}break}
        let name=unsafe{CStr::from_ptr((*entry).d_name.as_ptr())}.to_bytes();
        if name==b"."||name==b".."{continue}
        let Some(expected)=expected.iter().find(|e|e.as_bytes()==name)else{return Ok(false)};
        if !seen.insert(*expected){return Ok(false)}
    }
    owned_dir(dir)?;Ok(seen.len()==expected.len())
}
pub(super) fn inspect(base:&Path,lease_id:Uuid)->Result<QuickAssistantState>{
    ensure!(lease_id.get_version_num()==4&&base.file_name().and_then(|v|v.to_str())==Some("quick-assistant-transient"),"Invalid Quick Assistant journal identity");
    let dir=ordinary_dir(base)?;owned_dir(&dir)?;
    inspect_at(&dir,lease_id)
}
fn inspect_at(dir:&File,lease_id:Uuid)->Result<QuickAssistantState>{
    let mut f=open_at(dir,&cstr(&format!("lease-{lease_id}.jsonl"))?,libc::O_RDONLY,0)?;
    let m=f.metadata()?;ensure!(m.is_file()&&m.nlink()==1&&m.uid()==unsafe{libc::geteuid()}&&m.permissions().mode()&0o777==0o600&&m.len()<=JOURNAL_LIMIT,"Invalid Quick Assistant journal");
    verify_acl(&f)?;no_xattrs(&f)?;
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
    let mut pending=Vec::new();let mut names=std::collections::BTreeSet::new();let mut journals=std::collections::BTreeSet::new();
    for (index,entry) in fs::read_dir(base)?.enumerate(){
        ensure!(index<4096,"Quick Assistant recovery directory exceeds observation bound");
        let name=entry?.file_name();let Some(name)=name.to_str()else{anyhow::bail!("Unknown Quick Assistant recovery member")};
        if let Some(raw)=name.strip_prefix("lease-").and_then(|v|v.strip_suffix(".jsonl")){
            let id=Uuid::parse_str(raw).context("Unrecognized Quick Assistant recovery marker")?;
            ensure!(id.get_version_num()==4&&id.to_string()==raw,"Unrecognized Quick Assistant recovery marker");
            journals.insert(id);let state=inspect_at(&dir,id)?;
            if state.phase!=QuickAssistantPhase::Cleaned{ensure!(pending.len()<256,"Quick Assistant pending inspection exceeds bound");pending.push(state)}
        }else if let Ok(id)=Uuid::parse_str(name){
            ensure!(id.get_version_num()==4&&id.to_string()==name,"Unknown Quick Assistant private member");names.insert(id);
        }else{anyhow::bail!("Unknown Quick Assistant recovery member")}
    }
    ensure!(names.is_subset(&journals),"Quick Assistant orphan private directory; no recovery deletion");
    ensure!(!names.iter().any(|id|!pending.iter().any(|s|s.lease_id==*id)),"Cleaned Quick Assistant marker has unexpected private directory");
    ensure!(identity(&ordinary_dir(base)?)?==start,"Quick Assistant recovery root changed");
    pending.sort_by_key(|s|s.lease_id);Ok(pending)
}

#[cfg(test)]mod tests{
    use super::*;
    fn fixture()->Result<(tempfile::TempDir,PathBuf,PathBuf,PathBuf)>{
        let tmp=tempfile::tempdir()?;let canonical=tmp.path().canonicalize()?;let base=canonical.join("device").join("quick-assistant-transient");
        use std::os::unix::fs::DirBuilderExt;
        let mut builder=fs::DirBuilder::new();builder.mode(0o700);builder.create(base.parent().unwrap())?;
        let parent=ordinary_dir(base.parent().unwrap())?;set_new_acl(&parent)?;owned_dir(&parent)?;
        let lib=canonical.join("library");let study=canonical.join("studies");
        fs::create_dir(&lib)?;fs::create_dir(&study)?;
        Ok((tmp,base,lib,study))
    }
    fn settle(root:&mut PrivateRoot,state:&mut QuickAssistantState)->Result<()>{
        for phase in [QuickAssistantPhase::Stopping,QuickAssistantPhase::ArchivePending,QuickAssistantPhase::CleanupPending]{
            state.phase=phase;if phase==QuickAssistantPhase::CleanupPending{state.archive_revision=Some(1);}root.append(state)?;
        }
        Ok(())
    }
    #[test]
    #[ignore="requires actual local APFS and positive owner ACL/full-sync; no administrator permission or mount"]
    fn macos_private_empty_cleanup_preserves_unknown_members_and_restart_state()->Result<()>{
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
        assert!(root.read_candidate("tmp/unclassified-result",1024).is_err());
        assert_eq!(inspect(&base,state.lease_id)?.phase,QuickAssistantPhase::CleanupPending);
        // Explicit external fixture deletion stands in for a later exact
        // owner artifact action. The production cleanup never does this.
        fs::remove_file(root.workspace().join("tmp/unclassified-result"))?;
        assert!(root.remove_empty_tree()?);
        state.phase=QuickAssistantPhase::Cleaned;root.append(&state)?;
        assert_eq!(inspect(&base,state.lease_id)?.phase,QuickAssistantPhase::Cleaned);
        assert_eq!(inspect_pending(&base)?.iter().map(|s|s.lease_id).collect::<Vec<_>>(),vec![other_state.lease_id]);
        let orphan=base.join(Uuid::new_v4().to_string());fs::create_dir(&orphan)?;
        assert!(inspect_pending(&base).is_err());assert!(orphan.is_dir());
        fs::remove_dir(&orphan)?;
        assert!(!root.workspace().exists()&&other.workspace().exists());
        assert_eq!(fs::read(lib.join("keep"))?,b"library");assert_eq!(fs::read(study.join("keep"))?,b"study");
        Ok(())
    }
    #[test]
    #[ignore="requires actual local APFS and positive owner ACL/full-sync"]
    fn macos_replaced_root_and_symlink_are_not_removed()->Result<()>{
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
