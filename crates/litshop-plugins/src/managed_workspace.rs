//! Linux-only private managed workspace and explicit history restore.
//! No automatic adoption or cleanup; no remote restore of uncommitted history.
use crate::agent_profiles::{review_cwd, AgentLaunchReview};
use crate::acp_sessions::ManagedHistoryProof;
use sha2::{Digest,Sha256};
use anyhow::{ensure, Context, Result};
use fs2::FileExt;
use serde::{Deserialize, Serialize};
use std::{
    ffi::CString,
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    os::unix::{ffi::OsStrExt, fs::{DirBuilderExt, MetadataExt, OpenOptionsExt}},
    path::{Path, PathBuf},
};
const MAX_RECORD: u64 = 4096;
const MAX_WORKSPACES: usize = 64;

#[derive(Clone, Debug, PartialEq, Eq)]
struct PrivateRoot {
    path: PathBuf,
    fingerprint: String,
}
fn euid() -> u32 { unsafe { libc::geteuid() } }
fn ordinary_private_directory(path: &Path) -> Result<String> {
    ensure!(path.is_absolute() && path.canonicalize()? == path, "managed directory is not canonical");
    for ancestor in path.ancestors() {
        let m = fs::symlink_metadata(ancestor)?;
        ensure!(m.is_dir() && (m.uid() == 0 || m.uid() == euid())
            && m.mode() & 0o022 == 0, "unsafe managed directory ancestor");
    }
    let m = fs::symlink_metadata(path)?;
    ensure!(m.uid() == euid() && m.mode() & 0o777 == 0o700, "managed directory is not private");
    // Conservative allowlist of local filesystems with durable native IDs.
    let name = CString::new(path.as_os_str().as_bytes())?;
    let mut stat = std::mem::MaybeUninit::<libc::statfs>::uninit();
    ensure!(unsafe { libc::statfs(name.as_ptr(), stat.as_mut_ptr()) } == 0, "managed volume unavailable");
    let fs_type = unsafe { stat.assume_init() }.f_type as u64;
    ensure!(matches!(fs_type, 0xef53 | 0x58465342 | 0x9123683e), "managed workspace requires verified local ext/XFS/Btrfs filesystem");
    review_cwd(Some(path))?.1.context("missing managed directory identity")
}
impl PrivateRoot {
    fn inspect(path:&Path, library:&Path) -> Result<Self> {
        let library=library.canonicalize().context("library location must already exist")?;
        let fingerprint=ordinary_private_directory(path)?;
        ensure!(!path.starts_with(&library) && !library.starts_with(path), "managed root overlaps library");
        Ok(Self { path:path.to_owned(), fingerprint })
    }
    fn verify(&self, library:&Path)->Result<()> {
        ensure!(*self==Self::inspect(&self.path,library)?, "managed root changed after review");
        Ok(())
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Registration {
    version:u32,
    id:String,
    profile_id:String,
    profile_revision:u64,
    executable_sha256:String,
    root_fingerprint:String,
    registration_directory_fingerprint:String,
    cwd_fingerprint:String,
    lease_fingerprint:String,
}
fn valid_id(text:&str)->Result<String> {
    let id=uuid::Uuid::parse_str(text)?;
    ensure!(id.get_version_num()==4 && id.to_string()==text, "invalid managed workspace ID");
    Ok(text.to_owned())
}
fn private_file(path:&Path,create:bool)->Result<File> {
    let mut o=OpenOptions::new();
    o.read(true).write(true).custom_flags(libc::O_NOFOLLOW|libc::O_CLOEXEC).mode(0o600);
    if create {o.create_new(true);}
    let f=o.open(path)?;
    let m=f.metadata()?;
    ensure!(m.is_file()&&m.uid()==euid()&&m.nlink()==1&&m.mode()&0o777==0o600, "unsafe managed registration file");
    Ok(f)
}
fn lease_fingerprint(file:&File)->Result<String>{
    use sha2::{Digest,Sha256};
    use std::time::UNIX_EPOCH;
    let m=file.metadata()?;
    ensure!(m.is_file()&&m.nlink()==1&&m.uid()==euid()&&m.mode()&0o777==0o600,
        "unsafe managed lease file");
    let born=m.created().context("managed lease has no creation identity")?;
    let timestamp=match born.duration_since(UNIX_EPOCH){
        Ok(v)=>i128::try_from(v.as_nanos())?,
        Err(e)=>-i128::try_from(e.duration().as_nanos())?,
    };
    let mut digest=Sha256::new();
    digest.update(b"lit-managed-lease-v1\0");
    digest.update(m.dev().to_le_bytes());
    digest.update(m.ino().to_le_bytes());
    digest.update(timestamp.to_le_bytes());
    Ok(format!("{:x}",digest.finalize()))
}
fn read_registration(directory:&Path)->Result<Registration>{
    let mut bytes=Vec::new();
    private_file(&directory.join("registration.json"),false)?.take(MAX_RECORD+1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64<=MAX_RECORD,"oversized managed registration");
    Ok(serde_json::from_slice(&bytes)?)
}
fn sync_directory(path:&Path)->Result<()> {
    OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW|libc::O_DIRECTORY).open(path)?.sync_all()?;
    Ok(())
}
fn create_private_directory(path:&Path)->Result<()> {
    fs::DirBuilder::new().mode(0o700).create(path)?;
    ordinary_private_directory(path)?;
    Ok(())
}
/// Exact preview of a prospective workspace. Creating a preview does not write
/// anything. The root must have been set up by the app's future private-root
/// setup flow; callers cannot pass a path from imported history.
#[derive(Debug)]
pub struct WorkspacePreview {
    root:PrivateRoot,
    library:PathBuf,
    id:uuid::Uuid,
    review:AgentLaunchReview,
}
impl WorkspacePreview {
    pub fn new(root:&Path, library:&Path, review:AgentLaunchReview)->Result<Self>{
        ensure!(review.cwd().is_none(), "managed mode cannot override a fixed directory");
        review.reverify()?;
        let root=PrivateRoot::inspect(root,library)?;
        let id=uuid::Uuid::new_v4();
        Ok(Self{root,library:library.canonicalize()?,id,review})
    }
    pub fn id(&self)->String {self.id.to_string()}
    pub fn proposed_path(&self)->PathBuf { self.root.path.join(self.id()).join("workspace") }
    /// The exact preview is consumed. A denied request never creates files.
    /// Creation failure retains pending data; only a completely registered
    /// workspace can be reopened. No destructive recovery is attempted.
    pub fn approve(self, explicit_native_approval:bool)->Result<ManagedLease>{
        ensure!(explicit_native_approval, "explicit managed workspace creation approval required");
        self.root.verify(&self.library)?;
        self.review.reverify()?;
        // Cooperating allocations serialize count checking and creation.
        let gate_path=self.root.path.join(".allocating");
        let gate=match private_file(&gate_path,true) {
            Ok(f)=>f, Err(_)=>private_file(&gate_path,false)?,
        };
        gate.try_lock_exclusive().context("managed allocation already in progress")?;
        let count=fs::read_dir(&self.root.path)?.try_fold(0usize,|n,e|{
            let e=e?;
            Ok::<_,std::io::Error>(n+usize::from(e.file_name()!=".allocating"))
        })?;
        ensure!(count<MAX_WORKSPACES,"managed workspace count limit reached; review retained workspaces");
        self.root.verify(&self.library)?;
        let directory=self.root.path.join(self.id());
        create_private_directory(&directory)?;
        sync_directory(&self.root.path)?;
        let cwd=self.proposed_path();
        create_private_directory(&cwd)?;
        let lock=private_file(&directory.join("lease"),true)?;
        lock.try_lock_exclusive()?;
        let registration=Registration {
            version:1,id:self.id(),profile_id:self.review.profile().id.clone(),
            profile_revision:self.review.profile().revision,executable_sha256:self.review.sha256().to_owned(),
            root_fingerprint:self.root.fingerprint.clone(),registration_directory_fingerprint:ordinary_private_directory(&directory)?,
            cwd_fingerprint:ordinary_private_directory(&cwd)?,lease_fingerprint:lease_fingerprint(&lock)?,
        };
        let mut temp=tempfile::Builder::new().prefix(".pending-").tempfile_in(&directory)?;
        serde_json::to_writer(temp.as_file_mut(),&registration)?;
        temp.as_file_mut().flush()?;
        temp.as_file().sync_all()?;
        // The registration is the commit marker. A previous pending
        // directory is never silently adopted or overwritten.
        temp.persist_noclobber(directory.join("registration.json")).map_err(|_|anyhow::anyhow!("managed registration cannot commit"))?;
        sync_directory(&directory)?;
        let lease=ManagedLease{root:self.root,library:self.library,registration,cwd,lock};
        lease.verify(&self.review)?;
        Ok(lease)
    }
}
/// A non-clonable exclusive OS lease; dropping releases the advisory lock,
/// never deletes the working directory or contents. Hold for worker lifetime.
#[derive(Debug)]
pub struct ManagedLease {
    root:PrivateRoot,
    library:PathBuf,
    registration:Registration,
    cwd:PathBuf,
    lock:File,
}
impl ManagedLease {
    pub fn id(&self)->String {self.registration.id.clone()}
    pub fn path(&self)->&Path {&self.cwd}
    pub fn reopen(root:&Path,library:&Path,id:&str,review:&AgentLaunchReview,explicit_native_approval:bool)->Result<Self>{
        ensure!(explicit_native_approval,"explicit managed workspace reopen approval required");
        Self::inspect_locked(root,library,id,review)
    }
    fn inspect_locked(root:&Path,library:&Path,id:&str,review:&AgentLaunchReview)->Result<Self>{
        ensure!(review.cwd().is_none(),"managed mode cannot override fixed directory");
        let id=valid_id(id)?;
        let root=PrivateRoot::inspect(root,library)?;
        let directory=root.path.join(&id);
        ordinary_private_directory(&directory)?;
        let lock=private_file(&directory.join("lease"),false)?;
        lock.try_lock_exclusive().context("managed workspace already leased")?;
        let registration=read_registration(&directory)?;
        ensure!(registration.id==id,"managed registration ID mismatch");
        let lease=Self{root,library:library.canonicalize()?,registration,cwd:directory.join("workspace"),lock};
        lease.verify(review)?;
        Ok(lease)
    }
    fn history_identity(&self,remote:&str)->Result<ManagedHistoryProof>{
        ensure!(!remote.is_empty()&&remote.len()<=1024&&!remote.chars().any(char::is_control),"invalid managed remote ID");
        let mut registration=Sha256::new();
        registration.update(b"lit-managed-registration-v1\0");
        registration.update(serde_json::to_vec(&self.registration)?);
        let mut session=Sha256::new();
        session.update(b"lit-managed-remote-v1\0");
        session.update((remote.len() as u64).to_le_bytes());
        session.update(remote.as_bytes());
        Ok(ManagedHistoryProof{workspace_id:self.id(),registration_sha256:format!("{:x}",registration.finalize()),remote_id_sha256:format!("{:x}",session.finalize())})
    }
    fn binding_path(&self)->Result<PathBuf>{Ok(self.cwd.parent().context("invalid workspace path")?.join("history-binding.json"))}
    fn read_history_binding(&self)->Result<ManagedHistoryProof>{
        let mut bytes=Vec::new();
        private_file(&self.binding_path()?,false)?.take(MAX_RECORD+1).read_to_end(&mut bytes)?;
        ensure!(bytes.len() as u64<=MAX_RECORD,"invalid managed history binding size");
        let binding:ManagedHistoryProof=serde_json::from_slice(&bytes)?;
        binding.validate()?;Ok(binding)
    }
    /// Only a newly attached session can commit this marker. No clobber, no
    /// adoption of prior incomplete v86 registrations, no path in its bytes.
    pub(crate) fn commit_history(&self,review:&AgentLaunchReview,remote:&str)->Result<ManagedHistoryProof>{
        self.verify(review)?;
        let proof=self.history_identity(remote)?;
        let path=self.binding_path()?;
        let directory=path.parent().context("binding parent missing")?;
        let mut temp=tempfile::Builder::new().prefix(".history-pending-").tempfile_in(directory)?;
        serde_json::to_writer(temp.as_file_mut(),&proof)?;
        temp.as_file_mut().flush()?;temp.as_file().sync_all()?;
        temp.persist_noclobber(&path).map_err(|_|anyhow::anyhow!("managed history binding already exists or unavailable"))?;
        sync_directory(directory)?;
        self.verify_history(review,&proof,remote)?;
        Ok(proof)
    }
    pub(crate) fn verify_history(&self,review:&AgentLaunchReview,proof:&ManagedHistoryProof,remote:&str)->Result<()> {
        self.verify(review)?;
        proof.validate()?;
        ensure!(*proof==self.history_identity(remote)?&&*proof==self.read_history_binding()?,"managed history differs from local committed workspace or session");
        Ok(())
    }
    pub fn verify(&self,review:&AgentLaunchReview)->Result<()>{
        self.root.verify(&self.library)?;
        review.reverify()?;
        ensure!(review.cwd().is_none() && self.registration.version==1
            && self.registration.profile_id==review.profile().id
            && self.registration.profile_revision==review.profile().revision
            && self.registration.executable_sha256==review.sha256()
            && self.registration.root_fingerprint==self.root.fingerprint
            && self.registration.cwd_fingerprint==ordinary_private_directory(&self.cwd)?,
            "managed workspace identity or reviewed profile changed");
        let directory=self.cwd.parent().context("invalid workspace path")?;
        ensure!(ordinary_private_directory(directory)?==self.registration.registration_directory_fingerprint
            && read_registration(directory)?==self.registration,"managed registration replaced");
        // Both the original registration and the current path must bind the
        // held lock identity. A second opener cannot acquire a replacement
        // lock file while the first holder remains active on the old inode.
        let current=private_file(&directory.join("lease"),false)?;
        ensure!(lease_fingerprint(&current)?==self.registration.lease_fingerprint
            && lease_fingerprint(&self.lock)?==self.registration.lease_fingerprint,
            "managed lease file replaced");
        Ok(())
    }
}

/// Exact read-only inspection followed by an approval-time reacquisition.
/// The chosen root is a local native selection; history provides only the
/// opaque UUID and digest. No directory can be created by this restore path.
#[derive(Debug)]
pub struct ManagedRestorePreview{
    root:PathBuf,library:PathBuf,review:AgentLaunchReview,proof:ManagedHistoryProof,remote:String,path:PathBuf,
}
impl ManagedRestorePreview{
    pub(crate) fn inspect(root:&Path,library:&Path,review:AgentLaunchReview,proof:ManagedHistoryProof,remote:String)->Result<Self>{
        proof.validate()?;
        // Temporary advisory lease to atomically inspect exact committed
        // registration. Released before displaying review; no bytes written.
        let lease=ManagedLease::inspect_locked(root,library,&proof.workspace_id,&review)?;
        lease.verify_history(&review,&proof,&remote)?;
        let path=lease.path().to_owned();
        Ok(Self{root:root.to_owned(),library:library.canonicalize()?,review,proof,remote,path})
    }
    pub fn proposed_path(&self)->&Path{&self.path}
    pub(crate) fn approve(self,review:&AgentLaunchReview,proof:&ManagedHistoryProof,remote:&str,approved:bool)->Result<ManagedLease>{
        ensure!(approved,"explicit managed history approval required");
        ensure!(&self.proof==proof&&self.remote==remote&&self.review.profile()==review.profile()
            &&self.review.program()==review.program()&&self.review.sha256()==review.sha256(),"managed history review changed");
        self.review.reverify()?;
        let lease=ManagedLease::reopen(&self.root,&self.library,&proof.workspace_id,review,approved)?;
        ensure!(lease.path()==self.path,"managed workspace path changed");
        lease.verify_history(review,proof,remote)?;
        Ok(lease)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent_profiles::AgentProfile;
    struct Fixture {
        _temp: tempfile::TempDir,
        root: PathBuf,
        library: PathBuf,
        review: AgentLaunchReview,
    }
    impl Fixture {
        fn new()->Result<Self>{
            // Test only on the selected real local workspace volume; /tmp
            // is intentionally rejected (world-writable ancestor).
            let temp=tempfile::Builder::new().prefix(".managed-test-").tempdir_in(std::env::current_dir()?.canonicalize()?)?;
            let root=temp.path().join("private");
            let library=temp.path().join("library");
            create_private_directory(&root)?;
            create_private_directory(&library)?;
            let review=AgentProfile::new("test".into(),std::env::current_exe()?)?.review()?;
            Ok(Self{_temp:temp,root,library,review})
        }
        fn preview(&self)->Result<WorkspacePreview>{
            WorkspacePreview::new(&self.root,&self.library,self.review.clone())
        }
    }
    #[test]
    fn declined_preview_does_not_create_files()->Result<()> {
        let f=Fixture::new()?;
        let p=f.preview()?;
        let path=p.proposed_path();
        assert!(!path.exists());
        assert!(p.approve(false).is_err());
        assert_eq!(fs::read_dir(&f.root)?.count(),0);
        Ok(())
    }
    #[test]
    fn independent_leases_and_retained_content()->Result<()> {
        let f=Fixture::new()?;
        let a=f.preview()?.approve(true)?;
        let b=f.preview()?.approve(true)?;
        assert_ne!(a.id(),b.id());
        assert_ne!(a.path(),b.path());
        let id=a.id();
        let path=a.path().to_owned();
        fs::write(path.join("test.txt"),b"retained")?;
        assert!(ManagedLease::reopen(&f.root,&f.library,&id,&f.review,true).is_err());
        drop(a);
        assert!(ManagedLease::reopen(&f.root,&f.library,&id,&f.review,false).is_err());
        let restored=ManagedLease::reopen(&f.root,&f.library,&id,&f.review,true)?;
        assert_eq!(restored.path(),path);
        assert_eq!(fs::read(path.join("test.txt"))?,b"retained");
        restored.verify(&f.review)?;
        Ok(())
    }
    // Child uses only the synthetic fixture paths supplied by its parent test.
    #[test]
    fn managed_lease_child_probe()->Result<()> {
        let Some(root)=std::env::var_os("LIT_TEST_MANAGED_ROOT") else {return Ok(())};
        let root=PathBuf::from(root);
        let library=PathBuf::from(std::env::var_os("LIT_TEST_MANAGED_LIBRARY").context("fixture library")?);
        let id=std::env::var("LIT_TEST_MANAGED_ID")?;
        let mut profile=AgentProfile::new("test".into(),std::env::current_exe()?)?;
        profile.id=std::env::var("LIT_TEST_MANAGED_PROFILE")?;
        let review=profile.review()?;
        let result=ManagedLease::reopen(&root,&library,&id,&review,true);
        match std::env::var("LIT_TEST_MANAGED_EXPECT")?.as_str(){
            "locked"=>assert!(result.is_err()),
            "released"=>{result?.verify(&review)?;},
            _=>anyhow::bail!("unknown test expectation"),
        }
        Ok(())
    }
    #[test]
    fn leases_block_other_process_and_release_without_removal()->Result<()> {
        let f=Fixture::new()?;
        let a=f.preview()?.approve(true)?;
        let id=a.id();
        let path=a.path().to_owned();
        let probe=|expect:&str|->Result<()> {
            let output=std::process::Command::new(std::env::current_exe()?)
                .args(["--exact","managed_workspace::tests::managed_lease_child_probe","--nocapture"])
                .env("LIT_TEST_MANAGED_ROOT",&f.root)
                .env("LIT_TEST_MANAGED_LIBRARY",&f.library)
                .env("LIT_TEST_MANAGED_ID",&id)
                .env("LIT_TEST_MANAGED_PROFILE",&f.review.profile().id)
                .env("LIT_TEST_MANAGED_EXPECT",expect)
                .output()?;
            ensure!(output.status.success()&&String::from_utf8_lossy(&output.stdout).contains("1 passed"),
                "managed child probe failed: {}",String::from_utf8_lossy(&output.stdout));
            Ok(())
        };
        probe("locked")?;
        drop(a);
        assert!(path.exists());
        probe("released")?;
        Ok(())
    }
    #[test]
    fn reject_replacement_pending_profile_change_and_path_injection()->Result<()> {
        let f=Fixture::new()?;
        let a=f.preview()?.approve(true)?;
        let id=a.id();
        let path=a.path().to_owned();
        let old=path.with_file_name("retained-original");
        fs::rename(&path,&old)?;
        create_private_directory(&path)?;
        assert!(a.verify(&f.review).is_err());
        drop(a);
        assert!(ManagedLease::reopen(&f.root,&f.library,&id,&f.review,true).is_err());
        let b=f.preview()?.approve(true)?;
        let bid=b.id();
        let dir=b.path().parent().unwrap().to_owned();
        drop(b);
        let mut altered=f.review.profile().clone();
        altered.revision+=1;
        assert!(ManagedLease::reopen(&f.root,&f.library,&bid,&altered.review()?,true).is_err());
        fs::rename(dir.join("registration.json"),dir.join("pending-registration.json"))?;
        assert!(ManagedLease::reopen(&f.root,&f.library,&bid,&f.review,true).is_err());
        assert!(dir.join("pending-registration.json").exists());
        assert!(ManagedLease::reopen(&f.root,&f.library,"../library",&f.review,true).is_err());
        Ok(())
    }
    #[test]
    fn replaced_lock_cannot_admit_second_opener()->Result<()> {
        let f=Fixture::new()?;
        let a=f.preview()?.approve(true)?;
        let id=a.id();
        let directory=a.path().parent().unwrap();
        fs::rename(directory.join("lease"),directory.join("original-lease"))?;
        private_file(&directory.join("lease"),true)?;
        assert!(a.verify(&f.review).is_err());
        assert!(ManagedLease::reopen(&f.root,&f.library,&id,&f.review,true).is_err());
        drop(a);
        assert!(ManagedLease::reopen(&f.root,&f.library,&id,&f.review,true).is_err());
        Ok(())
    }
    #[test]
    fn reject_overlap_symlink_and_replaced_root()->Result<()> {
        let f=Fixture::new()?;
        assert!(WorkspacePreview::new(&f.root,&f.root,f.review.clone()).is_err());
        let symlink=f._temp.path().join("alias");
        std::os::unix::fs::symlink(&f.root,&symlink)?;
        assert!(WorkspacePreview::new(&symlink,&f.library,f.review.clone()).is_err());
        let p=f.preview()?;
        fs::rename(&f.root,f.root.with_file_name("retained-root"))?;
        create_private_directory(&f.root)?;
        assert!(p.approve(true).is_err());
        assert_eq!(fs::read_dir(&f.root)?.count(),0);
        Ok(())
    }
}
