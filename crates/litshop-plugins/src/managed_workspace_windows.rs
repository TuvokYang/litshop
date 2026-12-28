//! Windows-only managed workspace prerequisites. Not a sandbox and not yet
//! enabled as the managed launch backend: physical Windows tests are required.
//! The threat boundary is other ordinary Windows accounts, not administrators,
//! SYSTEM, or malicious code already running as the current account.
use crate::agent_profiles::AgentLaunchReview;
use anyhow::{ensure, Context, Result};
use fs2::FileExt;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions}, io::{Read, Write},
    os::windows::{ffi::OsStrExt, fs::OpenOptionsExt, io::{AsRawHandle, FromRawHandle}},
    path::{Component, Path, PathBuf, Prefix}, ptr::{null, null_mut},
};
use windows_sys::Win32::{
    Foundation::{CloseHandle, LocalFree, HANDLE, INVALID_HANDLE_VALUE, GENERIC_READ, GENERIC_WRITE},
    Security::{
        Authorization::{ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, GetSecurityInfo, SE_FILE_OBJECT},
        EqualSid, GetAce, GetSecurityDescriptorControl, GetTokenInformation, IsValidAcl, IsValidSid,
        ACCESS_ALLOWED_ACE, ACL, CONTAINER_INHERIT_ACE, DACL_SECURITY_INFORMATION, OBJECT_INHERIT_ACE,
        OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID, SECURITY_ATTRIBUTES,
        SE_DACL_PROTECTED, TOKEN_QUERY, TOKEN_USER, TokenUser,
    },
    Storage::FileSystem::*,
    System::Threading::{GetCurrentProcess, OpenProcessToken},
};

const MAX_RECORD: u64 = 4096;
const MAX_WORKSPACES: usize = 64;
const DRIVE_FIXED_VALUE:u32=3;
const FILE_PERSISTENT_ACLS_VALUE:u32=8;
const SDDL_REVISION_1:u32=1;

fn win(ok:i32,what:&str)->Result<()> {
    if ok==0 {return Err(std::io::Error::last_os_error()).context(what.to_owned());}
    Ok(())
}
fn wide(path:&Path)->Result<Vec<u16>>{
    let mut w:Vec<u16>=path.as_os_str().encode_wide().collect();
    ensure!(!w.contains(&0)&&w.len()<32760,"invalid Windows managed path");
    w.push(0);Ok(w)
}
struct LocalAllocation(*mut core::ffi::c_void);
impl Drop for LocalAllocation {
    fn drop(&mut self){if !self.0.is_null(){unsafe {LocalFree(self.0);}}}
}
struct Token(HANDLE);
impl Drop for Token {fn drop(&mut self){unsafe{CloseHandle(self.0);}}}
struct CurrentSid{storage:Vec<usize>}
impl CurrentSid{
    fn load()->Result<Self>{
        let mut raw:HANDLE=null_mut();
        win(unsafe{OpenProcessToken(GetCurrentProcess(),TOKEN_QUERY,&mut raw)},"open process token")?;
        let token=Token(raw);let mut n=0;
        unsafe{GetTokenInformation(token.0,TokenUser,null_mut(),0,&mut n);}
        ensure!(n>=std::mem::size_of::<TOKEN_USER>() as u32&&n<=65536,"invalid Windows SID size");
        let mut storage=vec![0usize;(n as usize).div_ceil(std::mem::size_of::<usize>())];
        win(unsafe{GetTokenInformation(token.0,TokenUser,storage.as_mut_ptr().cast(),n,&mut n)},"read current user token")?;
        let result=Self{storage};ensure!(unsafe{IsValidSid(result.sid())}!=0,"invalid token SID");
        Ok(result)
    }
    fn sid(&self)->PSID{unsafe{(*(self.storage.as_ptr().cast::<TOKEN_USER>())).User.Sid}}
    fn text(&self)->Result<String>{
        let mut raw:*mut u16=null_mut();
        win(unsafe{ConvertSidToStringSidW(self.sid(),&mut raw)},"convert token SID")?;
        let _guard=LocalAllocation(raw.cast());
        ensure!(!raw.is_null(),"missing SID string");
        let mut n=0usize;
        while n<256&&unsafe{*raw.add(n)}!=0{n+=1;}
        ensure!(n<256,"oversized Windows SID");
        let s=String::from_utf16(unsafe{std::slice::from_raw_parts(raw,n)})?;
        ensure!(s.starts_with("S-")&&s.bytes().all(|b|b==b'S'||b==b'-'||b.is_ascii_digit()),"invalid SID string");
        Ok(s)
    }
}

fn canonical_local(path:&Path)->Result<PathBuf>{
    ensure!(path.is_absolute()&&path.to_str().is_some_and(|s|s.len()<=4096&&!s.chars().any(char::is_control)),"managed path must be bounded absolute UTF-8");
    let first=path.components().next().context("empty managed path")?;
    let drive=match first{
        Component::Prefix(p)=>match p.kind(){Prefix::Disk(d)|Prefix::VerbatimDisk(d)=>d,_=>anyhow::bail!("managed workspace requires local fixed drive")},
        _=>anyhow::bail!("invalid Windows drive"),
    };
    // Check drive type before canonicalization, so a UNC/network alias cannot
    // be opened simply because it resolves to a path-looking string.
    let drive_root=format!("{}:\\",drive as char);
    ensure!(unsafe{GetDriveTypeW(wide(Path::new(&drive_root))?.as_ptr())}==DRIVE_FIXED_VALUE,"managed drive is not fixed local storage");
    let canonical=path.canonicalize()?;
    let same_local=matches!(canonical.components().next(),Some(Component::Prefix(p)) if matches!(p.kind(),Prefix::VerbatimDisk(d) if d.eq_ignore_ascii_case(&drive)));
    ensure!(same_local,"managed drive resolved elsewhere");
    // Accept conventional or verbatim drive spelling, never aliases, dots,
    // junctions, case aliases or short filenames. Callers can choose canonical
    // spelling explicitly in the native review.
    let text=path.to_str().context("invalid managed path")?;
    let prefixed=if text.starts_with(r"\\?\"){path.to_owned()}else{PathBuf::from(format!(r"\\?\{text}"))};
    ensure!(canonical==prefixed,"managed path must be canonical");
    Ok(canonical)
}

#[derive(Debug,Clone,PartialEq,Eq)]
struct Identity {volume:u64,id:[u8;16],born:i64}
impl Identity{
    fn digest(&self)->String{
        let mut h=Sha256::new();h.update(b"lit-managed-windows-v1\0");h.update(self.volume.to_le_bytes());h.update(self.id);h.update(self.born.to_le_bytes());format!("{:x}",h.finalize())
    }
}
fn inspect_handle(file:&File,directory:bool)->Result<Identity>{
    let h=file.as_raw_handle();
    let mut basic=FILE_BASIC_INFO::default();let mut id=FILE_ID_INFO::default();
    win(unsafe{GetFileInformationByHandleEx(h,FileBasicInfo,(&mut basic as *mut FILE_BASIC_INFO).cast(),std::mem::size_of::<FILE_BASIC_INFO>() as u32)},"read Windows object attributes")?;
    win(unsafe{GetFileInformationByHandleEx(h,FileIdInfo,(&mut id as *mut FILE_ID_INFO).cast(),std::mem::size_of::<FILE_ID_INFO>() as u32)},"read Windows file ID")?;
    ensure!(basic.CreationTime>0&&id.FileId.Identifier!=[0;16]
        &&basic.FileAttributes&FILE_ATTRIBUTE_REPARSE_POINT==0
        &&(basic.FileAttributes&FILE_ATTRIBUTE_DIRECTORY!=0)==directory,"managed object is reparse/wrong type or has no stable ID");
    let mut flags=0;let mut name=[0u16;32];
    win(unsafe{GetVolumeInformationByHandleW(h,null_mut(),0,null_mut(),null_mut(),&mut flags,name.as_mut_ptr(),name.len() as u32)},"verify managed volume")?;
    let fs_name=String::from_utf16(&name[..name.iter().position(|v|*v==0).unwrap_or(name.len())])?;
    ensure!(fs_name=="NTFS"&&flags&FILE_PERSISTENT_ACLS_VALUE!=0,"managed storage requires local NTFS persistent ACLs");
    if !directory{
        let mut info=BY_HANDLE_FILE_INFORMATION::default();
        win(unsafe{GetFileInformationByHandle(h,&mut info)},"inspect managed file link count")?;
        ensure!(info.nNumberOfLinks==1,"managed registration or lease has multiple hard links");
    }
    Ok(Identity{volume:id.VolumeSerialNumber,id:id.FileId.Identifier,born:basic.CreationTime})
}
fn verify_private(file:&File,directory:bool)->Result<Identity>{
    let identity=inspect_handle(file,directory)?;
    let user=CurrentSid::load()?;
    let mut owner:PSID=null_mut();let mut dacl:*mut ACL=null_mut();let mut raw:PSECURITY_DESCRIPTOR=null_mut();
    let status=unsafe{GetSecurityInfo(file.as_raw_handle(),SE_FILE_OBJECT,OWNER_SECURITY_INFORMATION|DACL_SECURITY_INFORMATION,&mut owner,null_mut(),&mut dacl,null_mut(),&mut raw)};
    let _guard=LocalAllocation(raw.cast());
    ensure!(status==0&&!owner.is_null()&&!dacl.is_null()&&!raw.is_null(),"cannot verify managed owner and DACL");
    ensure!(unsafe{IsValidSid(owner)!=0&&EqualSid(owner,user.sid())!=0&&IsValidAcl(dacl)!=0},"managed object owner/DACL invalid");
    let mut control=0u16;let mut revision=0u32;
    win(unsafe{GetSecurityDescriptorControl(raw,&mut control,&mut revision)},"inspect managed descriptor protection")?;
    ensure!(control&SE_DACL_PROTECTED!=0&&unsafe{(*dacl).AceCount}==1,"managed object must have protected single-user DACL");
    let mut ace=null_mut();
    win(unsafe{GetAce(dacl,0,&mut ace)},"inspect managed single-user ACE")?;
    ensure!(!ace.is_null(),"missing managed ACE");
    let a=ace.cast::<ACCESS_ALLOWED_ACE>();
    let expected_flags=if directory{(OBJECT_INHERIT_ACE|CONTAINER_INHERIT_ACE) as u8}else{0};
    let h=unsafe{(*a).Header};
    ensure!(h.AceType==0&&h.AceFlags==expected_flags&&h.AceSize as usize>=std::mem::size_of::<ACCESS_ALLOWED_ACE>(),"unexpected managed ACE type/flags");
    let sid=unsafe{std::ptr::addr_of_mut!((*a).SidStart).cast()};
    ensure!(unsafe{(*a).Mask==FILE_ALL_ACCESS&&IsValidSid(sid)!=0&&EqualSid(sid,user.sid())!=0},"managed DACL is not current-user full access only");
    Ok(identity)
}
struct SecurityDescriptor(LocalAllocation);
impl SecurityDescriptor{
    fn new(directory:bool)->Result<Self>{
        let sid=CurrentSid::load()?.text()?;
        let inheritance=if directory{"OICI"}else{""};
        let mut s:Vec<u16>=format!("O:{sid}D:P(A;{inheritance};FA;;;{sid})").encode_utf16().collect();s.push(0);
        let mut raw:PSECURITY_DESCRIPTOR=null_mut();
        win(unsafe{ConvertStringSecurityDescriptorToSecurityDescriptorW(s.as_ptr(),SDDL_REVISION_1,&mut raw,null_mut())},"build private Windows ACL")?;
        ensure!(!raw.is_null(),"missing private descriptor");Ok(Self(LocalAllocation(raw.cast())))
    }
    fn attrs(&self)->SECURITY_ATTRIBUTES{SECURITY_ATTRIBUTES{nLength:std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,lpSecurityDescriptor:self.0.0,bInheritHandle:0}}
}

// Hold every ancestor from drive root down, with no FILE_SHARE_DELETE or FILE_SHARE_WRITE.
// This prevents path component rename/replacement by other ordinary
// processes during creation/read. ACLs on the private object itself are
// verified by handles, not by a path security query.
#[derive(Debug)]
struct PinnedPath {path:PathBuf,handles:Vec<File>,identities:Vec<Identity>}
impl PinnedPath{
    fn open(path:&Path)->Result<Self>{
        let path=canonical_local(path)?;
        let mut ancestors:Vec<_>=path.ancestors().filter(|p|p.has_root()).collect();ancestors.reverse();
        let mut handles=Vec::new();let mut identities=Vec::new();
        for p in ancestors{
            let f=OpenOptions::new().access_mode(FILE_READ_ATTRIBUTES|READ_CONTROL)
                .share_mode(FILE_SHARE_READ)
                .custom_flags(FILE_FLAG_BACKUP_SEMANTICS|FILE_FLAG_OPEN_REPARSE_POINT).open(p)?;
            identities.push(inspect_handle(&f,true)?);handles.push(f);
        }
        ensure!(!handles.is_empty()&&canonical_local(&path)?==path,"managed path changed while pinning");
        Ok(Self{path,handles,identities})
    }
    fn identity(&self)->&Identity{self.identities.last().expect("nonempty pinned path")}
    fn verify_pins(&self)->Result<()>{
        ensure!(canonical_local(&self.path)?==self.path,"managed pathname changed");
        for (h,expected) in self.handles.iter().zip(&self.identities){
            ensure!(inspect_handle(h,true)?==*expected,"managed ancestor changed");
        }
        Ok(())
    }
    fn private(&self)->Result<Identity>{
        self.verify_pins()?;
        let id=verify_private(self.handles.last().expect("nonempty pinned path"),true)?;
        ensure!(&id==self.identity(),"managed directory replaced");Ok(id)
    }
}
fn create_directory(parent:&PinnedPath,name:&str)->Result<PinnedPath>{
    ensure!(!name.is_empty()&&name.len()<=96&&name.bytes().all(|b|b.is_ascii_alphanumeric()||b==b'-'||b==b'_'),"managed child name invalid");
    parent.verify_pins()?;
    let path=parent.path.join(name);
    let sd=SecurityDescriptor::new(true)?;let attrs=sd.attrs();
    win(unsafe{CreateDirectoryW(wide(&path)?.as_ptr(),&attrs)},"create new private Windows directory")?;
    let result=PinnedPath::open(&path)?;result.private()?;parent.verify_pins()?;
    ensure!(result.identities.starts_with(&parent.identities),"parent replaced during directory creation");
    Ok(result)
}
fn private_file(directory:&PinnedPath,name:&str,create:bool)->Result<File>{
    directory.private()?;
    let path=directory.path.join(name);
    let sd=if create{Some(SecurityDescriptor::new(false)?)}else{None};
    let attrs=sd.as_ref().map(|v|v.attrs());
    let raw=unsafe{CreateFileW(wide(&path)?.as_ptr(),GENERIC_READ|GENERIC_WRITE|READ_CONTROL,
        FILE_SHARE_READ|FILE_SHARE_WRITE,attrs.as_ref().map_or(null(),|v|v as *const _),
        if create{CREATE_NEW}else{OPEN_EXISTING},
        FILE_ATTRIBUTE_NORMAL|FILE_FLAG_OPEN_REPARSE_POINT,null_mut())};
    ensure!(raw!=INVALID_HANDLE_VALUE&&!raw.is_null(),"managed file open/create refused: {}",std::io::Error::last_os_error());
    let file=unsafe{File::from_raw_handle(raw)};
    verify_private(&file,false)?;Ok(file)
}

/// A root creation preview does not write anything. Its reviewed parent is
/// pinned until consumed; existing paths never adopted automatically.
#[derive(Debug)]
pub struct PrivateRootPreview{parent:PinnedPath,name:String}
impl PrivateRootPreview{
    pub fn new(parent:&Path,name:&str)->Result<Self>{
        ensure!(name=="litshop-Agent-Workspaces","root name must be exact dedicated name");
        let parent=PinnedPath::open(parent)?;
        ensure!(!parent.path.join(name).exists(),"managed root already exists");
        Ok(Self{parent,name:name.into()})
    }
    pub fn proposed_path(&self)->PathBuf{self.parent.path.join(&self.name)}
    pub fn approve(self,explicit_native_approval:bool)->Result<PathBuf>{
        ensure!(explicit_native_approval,"explicit native root approval required");
        let p=create_directory(&self.parent,&self.name)?;Ok(p.path.clone())
    }
}
fn disjoint(root:&PinnedPath,library:&Path)->Result<()>{
    let library=PinnedPath::open(library)?;
    ensure!(!root.identities.contains(library.identity())&&!library.identities.contains(root.identity()),"managed root overlaps library");
    Ok(())
}
#[derive(Debug,Clone,Serialize,Deserialize,PartialEq,Eq)]
#[serde(deny_unknown_fields)]
struct Registration{
    version:u32,id:String,profile_id:String,profile_revision:u64,executable_sha256:String,
    root_fingerprint:String,registration_directory_fingerprint:String,cwd_fingerprint:String,lease_fingerprint:String,
}
fn read_registration(dir:&PinnedPath)->Result<Registration>{
    let mut bytes=Vec::new();private_file(dir,"registration.json",false)?.take(MAX_RECORD+1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64<=MAX_RECORD,"oversized managed registration");
    Ok(serde_json::from_slice(&bytes)?)
}
fn valid_id(id:&str)->Result<()>{
    let u=uuid::Uuid::parse_str(id)?;
    ensure!(u.get_version_num()==4&&u.to_string()==id,"invalid managed workspace ID");Ok(())
}
#[derive(Debug)]
pub struct WorkspacePreview{root:PinnedPath,library:PathBuf,id:String,review:AgentLaunchReview}
impl WorkspacePreview{
    pub fn new(root:&Path,library:&Path,review:AgentLaunchReview)->Result<Self>{
        ensure!(review.cwd().is_none(),"managed mode cannot override a fixed directory");review.reverify()?;
        let root=PinnedPath::open(root)?;root.private()?;disjoint(&root,library)?;
        Ok(Self{root,library:canonical_local(library)?,id:uuid::Uuid::new_v4().to_string(),review})
    }
    pub fn id(&self)->String{self.id.clone()}
    pub fn proposed_path(&self)->PathBuf{self.root.path.join(&self.id).join("workspace")}
    pub fn approve(self,explicit_native_approval:bool)->Result<ManagedLease>{
        ensure!(explicit_native_approval,"explicit native managed workspace approval required");
        self.review.reverify()?;self.root.private()?;disjoint(&self.root,&self.library)?;
        let gate=private_file(&self.root,"allocating",true).or_else(|_|private_file(&self.root,"allocating",false))?;
        gate.try_lock_exclusive().context("managed allocation busy")?;
        let count=fs::read_dir(&self.root.path)?.try_fold(0usize,|n,e|Ok::<_,std::io::Error>(n+usize::from(e?.file_name()!="allocating")))?;
        ensure!(count<MAX_WORKSPACES,"managed workspace count limit");
        let directory=create_directory(&self.root,&self.id)?;let cwd=create_directory(&directory,"workspace")?;
        let lock=private_file(&directory,"lease",true)?;lock.try_lock_exclusive()?;
        let registration=Registration{version:1,id:self.id,profile_id:self.review.profile().id.clone(),profile_revision:self.review.profile().revision,
            executable_sha256:self.review.sha256().to_owned(),root_fingerprint:self.root.private()?.digest(),
            registration_directory_fingerprint:directory.private()?.digest(),cwd_fingerprint:cwd.private()?.digest(),lease_fingerprint:verify_private(&lock,false)?.digest()};
        // The directory ID is always new; an interrupted record is never
        // adopted. Exclusive create prevents replacement. Only a fully valid,
        // synced record can pass reopen. No destructive cleanup on failure.
        let mut record=private_file(&directory,"registration.json",true)?;
        let bytes=serde_json::to_vec(&registration)?;ensure!(bytes.len() as u64<=MAX_RECORD,"oversized managed registration");
        record.write_all(&bytes)?;record.sync_all()?;drop(record);
        let lease=ManagedLease{root:self.root,library:self.library,directory,cwd,lock,registration};lease.verify(&self.review)?;Ok(lease)
    }
}
#[derive(Debug)]
pub struct ManagedLease{root:PinnedPath,library:PathBuf,directory:PinnedPath,cwd:PinnedPath,lock:File,registration:Registration}
impl ManagedLease{
    pub fn id(&self)->String{self.registration.id.clone()}
    pub fn path(&self)->&Path{&self.cwd.path}
    pub fn reopen(root:&Path,library:&Path,id:&str,review:&AgentLaunchReview,explicit_native_approval:bool)->Result<Self>{
        ensure!(explicit_native_approval,"explicit native workspace reopen approval required");valid_id(id)?;
        let root=PinnedPath::open(root)?;root.private()?;disjoint(&root,library)?;
        let directory=PinnedPath::open(&root.path.join(id))?;directory.private()?;
        let cwd=PinnedPath::open(&directory.path.join("workspace"))?;cwd.private()?;
        let lock=private_file(&directory,"lease",false)?;lock.try_lock_exclusive().context("managed workspace already leased")?;
        let registration=read_registration(&directory)?;ensure!(registration.id==id,"managed workspace ID mismatch");
        let lease=Self{root,library:canonical_local(library)?,directory,cwd,lock,registration};lease.verify(review)?;Ok(lease)
    }
    pub fn verify(&self,review:&AgentLaunchReview)->Result<()>{
        review.reverify()?;disjoint(&self.root,&self.library)?;
        ensure!(review.cwd().is_none()&&self.registration.version==1&&self.registration.profile_id==review.profile().id
            &&self.registration.profile_revision==review.profile().revision&&self.registration.executable_sha256==review.sha256()
            &&self.root.private()?.digest()==self.registration.root_fingerprint
            &&self.directory.private()?.digest()==self.registration.registration_directory_fingerprint
            &&self.cwd.private()?.digest()==self.registration.cwd_fingerprint
            &&self.directory.identities.starts_with(&self.root.identities)
            &&self.cwd.identities.starts_with(&self.directory.identities)
            &&read_registration(&self.directory)?==self.registration,"managed workspace modified since review");
        let current=private_file(&self.directory,"lease",false)?;
        ensure!(verify_private(&self.lock,false)?.digest()==self.registration.lease_fingerprint
            &&verify_private(&current,false)?.digest()==self.registration.lease_fingerprint,"managed lease replaced");
        Ok(())
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    use crate::agent_profiles::AgentProfile;
    fn fixture()->Result<(tempfile::TempDir,PathBuf,PathBuf,AgentLaunchReview)>{
        let temp=tempfile::Builder::new().prefix("lit-managed-native-").tempdir_in(std::env::current_dir()?.canonicalize()?)?;
        let parent=temp.path().canonicalize()?;
        let root=PrivateRootPreview::new(&parent,"litshop-Agent-Workspaces")?.approve(true)?;
        let library=parent.join("library");fs::create_dir(&library)?;
        let review=AgentProfile::new("owned fixture".into(),std::env::current_exe()?)?.review()?;
        Ok((temp,root,library,review))
    }
    #[test]
    #[ignore="requires actual Windows NTFS/ACL runtime; not established by cross-check"]
    fn windows_declined_preview_does_not_create() -> Result<()> {
        let temp=tempfile::tempdir_in(std::env::current_dir()?.canonicalize()?)?;
        let p=PrivateRootPreview::new(&temp.path().canonicalize()?,"litshop-Agent-Workspaces")?;
        let path=p.proposed_path();assert!(p.approve(false).is_err());assert!(!path.exists());Ok(())
    }
    #[test]
    #[ignore="requires actual Windows NTFS/ACL runtime; not established by cross-check"]
    fn windows_independent_workspace_lease_reopen_and_retention()->Result<()>{
        let (_temp,root,library,review)=fixture()?;
        let preview=WorkspacePreview::new(&root,&library,review.clone())?;
        let path=preview.proposed_path();assert!(preview.approve(false).is_err());assert!(!path.exists());
        let a=WorkspacePreview::new(&root,&library,review.clone())?.approve(true)?;
        let b=WorkspacePreview::new(&root,&library,review.clone())?.approve(true)?;
        let id=a.id();let path=a.path().to_owned();assert_ne!(id,b.id());assert_ne!(path,b.path());
        fs::write(path.join("retained.txt"),b"owned synthetic content")?;
        assert!(ManagedLease::reopen(&root,&library,&id,&review,true).is_err());
        assert!(fs::rename(&path,path.with_file_name("renamed")).is_err(),"directory lease did not pin path");
        a.verify(&review)?;drop(a);drop(b);
        assert!(ManagedLease::reopen(&root,&library,&id,&review,false).is_err());
        let reopened=ManagedLease::reopen(&root,&library,&id,&review,true)?;
        reopened.verify(&review)?;assert_eq!(fs::read(path.join("retained.txt"))?,b"owned synthetic content");
        Ok(())
    }
    #[test]
    #[ignore="requires actual Windows NTFS/ACL runtime; not established by cross-check"]
    fn windows_reject_hardlinks_overlap_inherited_acl_and_wrong_profile()->Result<()>{
        let (_temp,root,library,review)=fixture()?;
        assert!(WorkspacePreview::new(&root,&root,review.clone()).is_err());
        // An ordinary inherited ACL is deliberately not accepted as a managed
        // private root, even if effective permissions happen to be restrictive.
        assert!(WorkspacePreview::new(&library,&root,review.clone()).is_err());
        let a=WorkspacePreview::new(&root,&library,review.clone())?.approve(true)?;
        let id=a.id();let dir=a.path().parent().context("missing fixture dir")?.to_owned();drop(a);
        let mut p=review.profile().clone();p.revision+=1;
        assert!(ManagedLease::reopen(&root,&library,&id,&p.review()?,true).is_err());
        fs::hard_link(dir.join("lease"),dir.join("lease-link"))?;
        assert!(ManagedLease::reopen(&root,&library,&id,&review,true).is_err());
        assert!(ManagedLease::reopen(&root,&library,"../library",&review,true).is_err());Ok(())
    }
}

/// Explicit, disposable-in-purpose (but not automatically deleted) physical
/// Windows diagnostic. This never enables the managed launch backend. It writes
/// only under one newly reviewed private directory, never an existing library.
#[derive(Debug)]
pub struct ManagedDiagnosticPreview {
    parent: PinnedPath,
    name: String,
}
#[derive(Debug, Serialize)]
pub struct ManagedDiagnosticReport {
    pub checked: Vec<&'static str>,
    pub all_passed: bool,
    pub managed_launch_enabled: bool,
    pub retained_artifacts: bool,
}
fn diagnostic_name(name: &str) -> bool {
    name.strip_prefix("litshop-Managed-Diagnostic-")
        .is_some_and(|id| valid_id(id).is_ok())
}
impl ManagedDiagnosticPreview {
    /// A native command-line preview: no directory is created here.
    pub fn new(parent: &Path) -> Result<Self> {
        let parent = PinnedPath::open(parent)?;
        let name = format!("litshop-Managed-Diagnostic-{}", uuid::Uuid::new_v4());
        ensure!(!parent.path.join(&name).exists(), "diagnostic path already exists");
        Ok(Self { parent, name })
    }
    pub fn proposed_path(&self) -> PathBuf {
        self.parent.path.join(&self.name)
    }
    /// Must be consumed only after explicit native confirmation. The caller's
    /// executable must be the diagnostic example (its own child probe mode).
    /// A failed or interrupted diagnostic retains its partial private fixture.
    pub fn run(self, approved: bool) -> Result<ManagedDiagnosticReport> {
        self.run_with_progress(approved, |_| {})
    }
    /// The callback is invoked only after a check passed; a caller can show
    /// completed steps even if a subsequent physical runtime check fails.
    pub fn run_with_progress(self, approved: bool, mut progress: impl FnMut(&'static str)) -> Result<ManagedDiagnosticReport> {
        ensure!(approved, "explicit diagnostic approval required");
        let container = create_directory(&self.parent, &self.name)?;
        ensure!(diagnostic_name(&self.name), "invalid diagnostic fixture ID");
        let library = create_directory(&container, "synthetic-library")?;
        let root = create_directory(&container, "managed-workspaces")?;
        let executable = std::env::current_exe()?.canonicalize()?;
        let review = crate::agent_profiles::AgentProfile::new(
            "owned Windows diagnostic".into(), executable.clone(),
        )?.review()?;
        let mut checked = Vec::new();
        let mut record = |check: &'static str| { checked.push(check); progress(check); };
        record("private_container_acl_owner_native_identity");
        let declined = WorkspacePreview::new(&root.path, &library.path, review.clone())?;
        let declined_path = declined.proposed_path();
        ensure!(declined.approve(false).is_err() && !declined_path.exists(),
            "declined workspace preview changed the filesystem");
        ensure!(WorkspacePreview::new(&root.path, &root.path, review.clone()).is_err(),
            "overlap was not rejected");
        record("decline_and_overlap_rejected");

        let a = WorkspacePreview::new(&root.path, &library.path, review.clone())?.approve(true)?;
        let b = WorkspacePreview::new(&root.path, &library.path, review.clone())?.approve(true)?;
        let id = a.id();
        let path = a.path().to_owned();
        ensure!(id != b.id() && path != b.path(), "independent workspace identity collision");
        a.verify(&review)?;
        b.verify(&review)?;
        // All marker content is synthetic; never read any user's literature.
        let marker = b"litshop Windows managed diagnostic\n";
        fs::write(path.join("retained-marker.txt"), marker)?;
        ensure!(fs::rename(&path, path.with_file_name("unexpected-rename")).is_err(),
            "live workspace directory rename unexpectedly succeeded");
        a.verify(&review)?;
        record("independent_workspace_identity_and_held_path");

        let probe = |expected: &str| -> Result<()> {
            use std::{os::windows::process::CommandExt, process::{Command, Stdio}, time::{Duration, Instant}};
            let mut child = Command::new(&executable)
                .arg("--owned-child-probe").arg(&container.path)
                .arg(&id).arg(&review.profile().id).arg(expected)
                .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null())
                .creation_flags(0x08000000) // CREATE_NO_WINDOW; diagnostic only
                .spawn().context("start owned diagnostic child")?;
            let deadline = Instant::now() + Duration::from_secs(20);
            let result = loop {
                match child.try_wait() {
                    Ok(Some(s)) => break s,
                    Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(50)),
                    _ => {
                        let _ = child.kill();
                        let _ = child.wait();
                        anyhow::bail!("owned diagnostic child failed or timed out");
                    }
                }
            };
            ensure!(result.success(), "owned cross-process lease probe failed: {expected}");
            Ok(())
        };
        probe("locked")?;
        drop(a);
        drop(b);
        probe("released")?;
        let reopened = ManagedLease::reopen(&root.path, &library.path, &id, &review, true)?;
        ensure!(fs::read(path.join("retained-marker.txt"))? == marker,
            "reopened marker differs");
        reopened.verify(&review)?;
        record("cross_process_exclusion_release_and_retention");
        drop(reopened);

        // An inherited DACL must never qualify as an explicitly protected,
        // current-user-only registration or lease file.
        fs::write(library.path.join("inherited-marker.txt"), b"synthetic")?;
        ensure!(private_file(&library, "inherited-marker.txt", false).is_err(),
            "inherited file DACL was accepted");
        record("inherited_acl_rejected");

        let directory = PinnedPath::open(&root.path.join(&id))?;
        directory.private()?;
        let old_path = directory.path.join("workspace");
        let archived = directory.path.join("retained-original-workspace");
        fs::rename(&old_path, &archived)?;
        let replacement = create_directory(&directory, "workspace")?;
        drop(replacement);
        ensure!(ManagedLease::reopen(&root.path, &library.path, &id, &review, true).is_err(),
            "replacement workspace accepted");
        ensure!(fs::read(archived.join("retained-marker.txt"))? == marker,
            "replacement test lost original marker");
        record("replacement_identity_rejected_original_retained");

        // A different workspace keeps hardlink rejection independent of a
        // prior identity failure in the first workspace.
        let c = WorkspacePreview::new(&root.path, &library.path, review.clone())?.approve(true)?;
        let cid = c.id();
        let cdir = c.path().parent().context("missing diagnostic lease dir")?.to_owned();
        drop(c);
        fs::hard_link(cdir.join("lease"), cdir.join("lease-link"))?;
        ensure!(ManagedLease::reopen(&root.path, &library.path, &cid, &review, true).is_err(),
            "hardlinked lease was accepted");
        record("hardlink_lease_rejected");

        Ok(ManagedDiagnosticReport {
            checked, all_passed: true, managed_launch_enabled: false, retained_artifacts: true,
        })
    }
}

/// Internal diagnostic-child mode, not a general reopen/launch CLI.
/// The child never creates anything, and verifies the dedicated private
/// container and synthetic fixture paths before opening a lease. Even the
/// released-path test does not start an ACP process.
pub fn run_owned_diagnostic_child(container: &Path, id: &str, profile_id: &str, expected: &str) -> Result<()> {
    ensure!(matches!(expected, "locked" | "released"), "invalid diagnostic child mode");
    valid_id(id)?;
    valid_id(profile_id)?;
    let name = container.file_name().and_then(|s| s.to_str()).context("invalid diagnostic container name")?;
    ensure!(diagnostic_name(name), "not an owned managed diagnostic container");
    let container = PinnedPath::open(container)?;
    container.private()?;
    let library = PinnedPath::open(&container.path.join("synthetic-library"))?;
    let root = PinnedPath::open(&container.path.join("managed-workspaces"))?;
    library.private()?;
    root.private()?;
    let mut profile = crate::agent_profiles::AgentProfile::new(
        "owned Windows diagnostic".into(), std::env::current_exe()?.canonicalize()?,
    )?;
    profile.id = profile_id.to_owned();
    let review = profile.review()?;
    let result = ManagedLease::reopen(&root.path, &library.path, id, &review, true);
    match expected {
        "locked" => ensure!(result.is_err(), "cross-process lease admitted second opener"),
        "released" => result?.verify(&review)?,
        _ => unreachable!(),
    }
    Ok(())
}
