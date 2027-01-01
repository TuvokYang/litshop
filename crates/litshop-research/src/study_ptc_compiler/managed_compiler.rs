//! Owner-only identity review of fixed application-managed compiler slots.
//! Neither the reviewed compiler nor the held scratch directory grants a
//! production process launch. No PATH lookup, install, Agent profile reuse,
//! provider call, plugin execution, or diagnostic mutation is provided.
use super::{compiler_scratch::CompilerScratch,digest,PtcLanguage,PY,TS,SOURCE_MAX};
use crate::{study_project::StudyProject,study_workspace::WorkspaceLease};
use anyhow::{ensure,Context,Result};
use litshop_plugins::execution_result_guard::ResultGuard;
use sha2::{Digest,Sha256};
use std::{ffi::CString,fs::{self,File,Metadata},os::{fd::{AsRawFd,FromRawFd,RawFd},unix::{ffi::OsStrExt,fs::{FileExt,MetadataExt}}},path::{Path,PathBuf},time::{Duration,Instant}};
use uuid::Uuid;

const DIR_FLAGS:i32=libc::O_RDONLY|libc::O_DIRECTORY|libc::O_CLOEXEC|libc::O_NOFOLLOW;
const REL_RESOLVE:u64=0x01|0x02|0x04|0x08; // NO_XDEV, NO_MAGICLINKS, NO_SYMLINKS, BENEATH
const PROGRAM_MAX:u64=256*1024*1024;
const LIB_MAX:u64=10*1024*1024;
const REVIEW_TTL:Duration=Duration::from_secs(120);
const TS_DIR:&str="typescript-5.7.3/lib";
const TS_PINS:[(&str,&str);5]=[
    ("typescript.js","0fba5508ecbe50cd00a45f132a76582fb22a4ec55769fd3d794fd0e026f9fb67"),
    ("lib.es5.d.ts","e41c290ef7dd7dab3493e6cbe5909e0148edf4a8dad0271be08edec368a0f7b9"),
    ("lib.es2015.promise.d.ts","0dc1e7ceda9b8b9b455c3a2d67b0412feab00bd2f66656cd8850e8831b08b537"),
    ("lib.decorators.d.ts","8e7f8264d0fb4c5339605a15daadb037bf238c10b654bb3eee14208f860a32ea"),
    ("lib.decorators.legacy.d.ts","782dec38049b92d4e85c1585fbea5474a219c6984a35b004963b00beb1aab538"),
];
fn slot(language:PtcLanguage)->&'static str{match language{PtcLanguage::TypeScript=>"node/bin/node",PtcLanguage::Python=>"python/bin/python3"}}
fn driver(language:PtcLanguage)->&'static str{match language{PtcLanguage::TypeScript=>TS,PtcLanguage::Python=>PY}}
fn sha(bytes:&[u8])->String{format!("{:x}",Sha256::digest(bytes))}
fn owner()->u32{unsafe{libc::geteuid()}}
#[repr(C)]
struct OpenHow{flags:u64,mode:u64,resolve:u64}
fn open_at(parent:RawFd,name:&[u8],flags:i32,resolve:u64)->Result<File>{
    let name=CString::new(name)?;let how=OpenHow{flags:flags as u64,mode:0,resolve};
    let fd=unsafe{libc::syscall(libc::SYS_openat2,parent,name.as_ptr(),&how,std::mem::size_of::<OpenHow>())};
    ensure!(fd>=0,"managed compiler slot unavailable");
    // SAFETY: an unopened descriptor returned by successful openat2.
    Ok(unsafe{File::from_raw_fd(fd as RawFd)})
}
type DirId=(u64,u64);
fn directory_identity(file:&File,private:bool)->Result<DirId>{
    let m=file.metadata()?;
    ensure!(m.is_dir()&&m.uid()==owner()&&m.mode()&0o022==0&&(!private||m.mode()&0o777==0o700),
        "unsafe managed compiler directory");
    Ok((m.dev(),m.ino()))
}
fn root_handle(path:&Path)->Result<File>{
    ensure!(path.is_absolute()&&path.canonicalize()?==path,"managed compiler root unavailable");
    for ancestor in path.ancestors(){
        let m=fs::symlink_metadata(ancestor)?;
        ensure!(m.is_dir()&&(m.uid()==0||m.uid()==owner())&&m.mode()&0o022==0,
            "unsafe managed compiler root ancestor");
    }
    let f=open_at(libc::AT_FDCWD,path.as_os_str().as_bytes(),DIR_FLAGS,0x02|0x04)?;
    directory_identity(&f,true)?;Ok(f)
}
fn fixed_dir(root:&File,path:&str)->Result<File>{
    let mut dir=root.try_clone()?;
    for component in path.split('/').filter(|s|!s.is_empty()){
        dir=open_at(dir.as_raw_fd(),component.as_bytes(),DIR_FLAGS,REL_RESOLVE)?;
        directory_identity(&dir,false)?;
    }
    Ok(dir)
}
#[derive(Clone,Debug,Eq,PartialEq,serde::Serialize)]
struct FileId{dev:u64,ino:u64,len:u64,mtime:i64,mtime_ns:i64,ctime:i64,ctime_ns:i64,mode:u32}
fn file_id(m:&Metadata,max:u64)->Result<FileId>{
    ensure!(m.is_file()&&m.uid()==owner()&&m.nlink()==1&&m.mode()&0o022==0&&m.len()>0&&m.len()<=max,
        "unsafe or unavailable managed compiler member");
    Ok(FileId{dev:m.dev(),ino:m.ino(),len:m.len(),mtime:m.mtime(),mtime_ns:m.mtime_nsec(),
        ctime:m.ctime(),ctime_ns:m.ctime_nsec(),mode:m.mode()})
}
#[derive(Clone,Debug,Eq,PartialEq,serde::Serialize)]
struct FileWitness{id:FileId,sha256:String}
struct PinnedFile{file:File,witness:FileWitness}
fn fixed_file(root:&File,relative:&str,max:u64,executable:bool)->Result<PinnedFile>{
    let (parent,leaf)=relative.rsplit_once('/').context("invalid fixed managed compiler slot")?;
    let parent=fixed_dir(root,parent)?;
    // O_PATH observes the entry before opening bytes; never open a device,
    // FIFO, link or other special member directly for I/O.
    let entry=open_at(parent.as_raw_fd(),leaf.as_bytes(),libc::O_PATH|libc::O_CLOEXEC|libc::O_NOFOLLOW,REL_RESOLVE)?;
    let before=file_id(&entry.metadata()?,max)?;
    ensure!(!executable||(before.mode&0o111!=0&&before.mode&0o6000==0),"managed compiler is not an ordinary executable");
    let file=File::open(format!("/proc/self/fd/{}",entry.as_raw_fd()))?;
    ensure!(file_id(&file.metadata()?,max)?==before,"managed compiler changed during open");
    if executable{
        let mut header=[0u8;20];file.read_exact_at(&mut header,0)?;
        let kind=u16::from_le_bytes([header[16],header[17]]);
        let machine=u16::from_le_bytes([header[18],header[19]]);
        ensure!(&header[..4]==b"\x7fELF"&&header[4]==2&&header[5]==1&&matches!(kind,2|3)
            &&((cfg!(target_arch="x86_64")&&machine==62)||(cfg!(target_arch="aarch64")&&machine==183)),
            "managed compiler must be a native ELF program for this platform");
    }
    let mut h=Sha256::new();let mut at=0u64;let mut buf=[0u8;65536];
    loop{let n=file.read_at(&mut buf,at)?;if n==0{break;}at=at.checked_add(n as u64).context("managed compiler byte overflow")?;
        ensure!(at<=max,"managed compiler exceeded byte limit");h.update(&buf[..n]);}
    let named=open_at(parent.as_raw_fd(),leaf.as_bytes(),libc::O_PATH|libc::O_CLOEXEC|libc::O_NOFOLLOW,REL_RESOLVE)?;
    ensure!(at==before.len&&file_id(&file.metadata()?,max)?==before&&file_id(&named.metadata()?,max)?==before,
        "managed compiler changed while hashing");
    Ok(PinnedFile{file,witness:FileWitness{id:before,sha256:format!("{:x}",h.finalize())}})
}
#[derive(Clone,Debug,Eq,PartialEq,serde::Serialize)]
struct ToolchainWitness{
    root:DirId,program:FileWitness,libs:Vec<(&'static str,FileWitness)>,
}
struct Toolchain{
    path:PathBuf,language:PtcLanguage,root:File,program:PinnedFile,libs:Vec<(&'static str,PinnedFile)>,
}
impl Toolchain{
    fn open(path:&Path,language:PtcLanguage)->Result<Self>{
        let root=root_handle(path)?;
        let program=fixed_file(&root,slot(language),PROGRAM_MAX,true)?;
        let mut libs=vec![];
        if language==PtcLanguage::TypeScript{
            for (name,pin) in TS_PINS{
                let file=fixed_file(&root,&format!("{TS_DIR}/{name}"),LIB_MAX,false)?;
                ensure!(file.witness.sha256==pin,"managed TypeScript library pin mismatch");
                libs.push((name,file));
            }
        }
        let current=root_handle(path)?;
        ensure!(directory_identity(&root,true)?==directory_identity(&current,true)?,"managed compiler root changed");
        Ok(Self{path:path.to_owned(),language,root,program,libs})
    }
    fn witness(&self)->Result<ToolchainWitness>{
        Ok(ToolchainWitness{root:directory_identity(&self.root,true)?,program:self.program.witness.clone(),
            libs:self.libs.iter().map(|(name,file)|(*name,file.witness.clone())).collect()})
    }
    fn revalidate(&self)->Result<()>{
        let current=Self::open(&self.path,self.language)?;
        ensure!(current.witness()?==self.witness()?&&file_id(&self.program.file.metadata()?,PROGRAM_MAX)?==self.program.witness.id,
            "reviewed managed compiler changed");
        for (_,file) in &self.libs{
            ensure!(file_id(&file.file.metadata()?,LIB_MAX)?==file.witness.id,"reviewed TypeScript library changed");
        }
        Ok(())
    }
}

/// One local owner's exact review. This is identity and explicit trust in
/// the device's fixed managed compiler/runtime installation, NOT a signed
/// vendor/distribution attestation, sandbox, arbitrary external binary
/// verification service, or AI permission. Python's standard library and
/// dynamic runtime remain part of that locally trusted installation.
#[allow(dead_code)]
pub(super) struct ManagedCompilerReview<'a>{
    project:StudyProject,workspace:&'a WorkspaceLease,generation:u64,
    toolchain:Toolchain,scratch:CompilerScratch<'a>,source:Vec<u8>,guard:ResultGuard,expires:Instant,
    summary:ManagedCompilerSummary,
}
#[allow(dead_code)]
pub(super) struct ManagedCompilerSummary{
    pub language:PtcLanguage,pub executable_sha256:String,pub pinned_library_sha256:Option<String>,
    pub source_sha256:String,pub driver_sha256:String,pub review_sha256:String,
}
#[allow(dead_code)]
impl<'a> ManagedCompilerReview<'a>{
    /// The application owns this fixed device-local root selection.
    /// No tool, model, package, profile or arbitrary path may select it.
    pub(super) fn prepare(project:&StudyProject,workspace:&'a WorkspaceLease,language:PtcLanguage,source:&[u8],guard:&ResultGuard,current:&dyn Fn()->bool)->Result<Self>{
        let registry=litshop_plugins::agent_profiles::default_registry_path()?;
        let root=registry.parent().context("managed compiler root unavailable")?.join("ptc-runtime");
        Self::prepare_at(&root,project,workspace,language,source,guard,current)
    }
    fn scope(project:&StudyProject,workspace:&WorkspaceLease,root:&Path)->Result<u64>{
        project.revalidate()?;
        workspace.verify_ptc_root_review(&project.review_workspace()?)?;
        // Neither the literature store, research metadata, nor the Agent's
        // selected execution workspace can be used as the managed slot.
        for path in [project.root(),project.workspace(),project.bound_library()]{
            ensure!(!root.starts_with(path)&&!path.starts_with(root),"managed compiler root overlaps research or library");
        }
        Ok(project.snapshot()?.generation)
    }
    fn prepare_at(root:&Path,project:&StudyProject,workspace:&'a WorkspaceLease,language:PtcLanguage,source:&[u8],guard:&ResultGuard,current:&dyn Fn()->bool)->Result<Self>{
        let expires=Instant::now()+REVIEW_TTL;
        ensure!(current()&&!source.is_empty()&&source.len()<=SOURCE_MAX&&std::str::from_utf8(source).is_ok(),
            "invalid or unavailable compiler review");
        guard.check_bytes(source)?;
        let generation=Self::scope(project,workspace,root)?;
        let scratch_proof=workspace.temporary_directory_proof()?;
        let scratch_stamp=workspace.ptc_temporary_stamp(&scratch_proof)?;
        let workspace_stamp=workspace.ptc_workspace_stamp()?;
        let scratch=CompilerScratch::prepare(workspace,scratch_proof)?;
        let toolchain=Toolchain::open(root,language)?;
        let witness=toolchain.witness()?;
        let evidence=serde_json::to_vec(&witness)?;
        let library_evidence=serde_json::to_vec(&witness.libs)?;
        let executable_sha256=witness.program.sha256.clone();
        let pinned_library_sha256=(language==PtcLanguage::TypeScript).then(||sha(&library_evidence));
        let source_sha256=sha(source);let driver_sha256=sha(driver(language).as_bytes());
        let nonce=Uuid::new_v4();
        let review_sha256=digest(&[b"litshop-managed-ptc-compiler-review-v1",nonce.as_bytes(),workspace.project_id().as_bytes(),
            &generation.to_be_bytes(),workspace_stamp.as_bytes(),scratch_stamp.as_bytes(),slot(language).as_bytes(),&evidence,source_sha256.as_bytes(),driver_sha256.as_bytes()]);
        let value=Self{project:project.clone(),workspace,generation,toolchain,scratch,source:source.to_vec(),guard:guard.clone(),expires,
            summary:ManagedCompilerSummary{language,executable_sha256,pinned_library_sha256,source_sha256,driver_sha256,review_sha256}};
        value.revalidate(current)?;Ok(value)
    }
    // Cross-module joined *fixture* only. Never let a runtime caller
    // select an interpreter root or bypass the fixed managed production slot.
    #[cfg(all(test,any(target_arch="x86_64",target_arch="aarch64")))]
    pub(super) fn prepare_fixture_at(root:&Path,project:&StudyProject,workspace:&'a WorkspaceLease,language:PtcLanguage,source:&[u8],guard:&ResultGuard,current:&dyn Fn()->bool)->Result<Self>{
        Self::prepare_at(root,project,workspace,language,source,guard,current)
    }
    fn revalidate(&self,current:&dyn Fn()->bool)->Result<()>{
        ensure!(current()&&Instant::now()<self.expires,"managed compiler review unavailable");
        ensure!(Self::scope(&self.project,self.workspace,&self.toolchain.path)?==self.generation,"managed compiler research changed");
        self.scratch.revalidate()?;self.toolchain.revalidate()?;
        self.guard.check_bytes(&self.source)?;
        ensure!(current()&&Instant::now()<self.expires,"managed compiler review unavailable");Ok(())
    }
    pub(super) fn summary(&self)->&ManagedCompilerSummary{&self.summary}
    pub(super) fn approve(self,approved:bool,review_sha256:&str,current:&dyn Fn()->bool)->Result<ManagedCompilerAdmission<'a>>{
        ensure!(approved&&review_sha256==self.summary.review_sha256,"managed compiler review declined or changed");
        self.revalidate(current)?;Ok(ManagedCompilerAdmission{review:self})
    }
}

/// Move-only admission; no production execution method. The actual owner
/// package proof and scoped diagnostic publication must be integrated before
/// native UI is entitled to invoke a compiler.
#[allow(dead_code)]
pub(super) struct ManagedCompilerAdmission<'a>{review:ManagedCompilerReview<'a>}
#[cfg(all(test,any(target_arch="x86_64",target_arch="aarch64")))]
use super::compiler_containment::{self,ChildOutcome,PythonProbe};
#[cfg(all(test,any(target_arch="x86_64",target_arch="aarch64")))]
#[derive(Clone,Copy)]
enum FixturePurpose{
    Check,
    Probe{kind:PythonProbe,timeout:Duration,cancel_after:Option<Duration>,limit:usize},
}
#[cfg(all(test,any(target_arch="x86_64",target_arch="aarch64")))]
enum FixtureRun{Report(super::Report),Probe(ChildOutcome)}
#[cfg(all(test,any(target_arch="x86_64",target_arch="aarch64")))]
impl ManagedCompilerAdmission<'_>{
    pub(super) fn fixture_check_receipt(self,current:&dyn Fn()->bool)->Result<super::compile_receipt::CompileOnlyReceipt>{
        // Copy only inert exact review metadata; this actual admission is
        // consumed by one fixed driver call before strict receipt parsing.
        let reviewed=self.review.summary();
        let scope=ManagedCompilerSummary{language:reviewed.language,executable_sha256:reviewed.executable_sha256.clone(),
            pinned_library_sha256:reviewed.pinned_library_sha256.clone(),source_sha256:reviewed.source_sha256.clone(),
            driver_sha256:reviewed.driver_sha256.clone(),review_sha256:reviewed.review_sha256.clone()};
        let source=self.review.source.clone();let guard=self.review.guard.clone();let expires=self.review.expires;
        let report=self.fixture_check(current)?;
        ensure!(current()&&Instant::now()<expires,"managed compiler fixture result review changed");
        let receipt=super::compile_receipt::CompileOnlyReceipt::from_report(report,&scope,&source,&guard)?;
        ensure!(current()&&Instant::now()<expires,"managed compiler fixture result review changed");
        receipt.validate_disclosure(&guard)?;Ok(receipt)
    }
    fn fixture_check(self,current:&dyn Fn()->bool)->Result<super::Report>{
        match self.fixture_run(FixturePurpose::Check,current)?{
            FixtureRun::Report(report)=>Ok(report),
            FixtureRun::Probe(_)=>anyhow::bail!("invalid compiler fixture result"),
        }
    }
    fn fixture_probe(self,kind:PythonProbe,timeout:Duration,cancel_after:Option<Duration>,limit:usize)->Result<ChildOutcome>{
        match self.fixture_run(FixturePurpose::Probe{kind,timeout,cancel_after,limit},&||true)?{
            FixtureRun::Probe(result)=>Ok(result),
            FixtureRun::Report(_)=>anyhow::bail!("invalid compiler probe result"),
        }
    }
    fn fixture_run(self,purpose:FixturePurpose,current:&dyn Fn()->bool)->Result<FixtureRun>{
        use std::{os::unix::process::CommandExt,process::{Command,Stdio}};
        self.review.revalidate(current)?;
        let ManagedCompilerReview{project,workspace,generation,toolchain,scratch,source,guard,expires,..}=self.review;
        // Execute the exact still-held native ELF descriptor, not a second
        // pathname resolution. The reviewed argv[0] preserves trusted local
        // runtime/stdlib discovery.
        let mut command=Command::new(format!("/proc/self/fd/{}",toolchain.program.file.as_raw_fd()));
        command.arg0(toolchain.path.join(slot(toolchain.language)));
        match (toolchain.language,purpose){
            (PtcLanguage::TypeScript,FixturePurpose::Check)=>{
                command.args(["--max-old-space-size=128","--no-addons","--no-global-search-paths","-e",TS]).arg(toolchain.path.join(TS_DIR));
            },
            (PtcLanguage::Python,FixturePurpose::Check)=>{command.args(["-I","-S","-B","-c",PY]);}
            (PtcLanguage::Python,FixturePurpose::Probe{kind,..})=>{command.args(["-I","-S","-B","-c",kind.script()]);}
            _=>anyhow::bail!("probe requires fixed managed Python"),
        }
        command.env_clear().stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
        if toolchain.language==PtcLanguage::Python{compiler_containment::fence_fixed_python(&mut command);}
        // The TypeScript fixture is explicitly test-only and still has no
        // dedicated Node containment capability; do not apply a Python
        // no-thread policy to it or claim filesystem confinement.
        let bound=scratch.bind(command)?;
        toolchain.revalidate()?;guard.check_bytes(&source)?;
        ensure!(ManagedCompilerReview::scope(&project,workspace,&toolchain.path)?==generation&&current()&&Instant::now()<expires,
            "managed compiler fixture review unavailable");
        let started=Instant::now();
        let child=bound.fixture_spawn(&||current()&&Instant::now()<expires)?;
        // Keep the actual toolchain handles live until the child has reaped.
        let result=match (toolchain.language,purpose){
            (PtcLanguage::TypeScript,FixturePurpose::Check)=>{
                FixtureRun::Report(super::read_fixed_compiler_report(child,source.clone())?)
            }
            (PtcLanguage::Python,FixturePurpose::Check)=>{
                let deadline=expires.min(started+Duration::from_secs(10));
                match compiler_containment::read_bounded_python(child,&source,deadline,current,super::OUTPUT_MAX)?{
                    ChildOutcome::Completed(bytes)=>FixtureRun::Report(super::decode_fixed_compiler_report(&bytes)?),
                    ChildOutcome::Stopped{reason,..}=>anyhow::bail!("fixed Python compiler fixture stopped: {:?}",reason),
                }
            }
            (PtcLanguage::Python,FixturePurpose::Probe{timeout,cancel_after,limit,..})=>{
                let deadline=expires.min(started+timeout);
                let running_since=Instant::now();
                let live=||current()&&cancel_after.is_none_or(|duration|running_since.elapsed()<duration);
                FixtureRun::Probe(compiler_containment::read_bounded_python(child,&[],deadline,&live,limit)?)
            }
            _=>unreachable!("invalid fixture rejected before spawn"),
        };
        toolchain.revalidate()?;guard.check_bytes(&source)?;
        ensure!(ManagedCompilerReview::scope(&project,workspace,&toolchain.path)?==generation&&current()&&Instant::now()<expires,
            "managed compiler fixture result review changed");
        Ok(result)
    }
}

#[cfg(all(test,any(target_arch="x86_64",target_arch="aarch64")))]
mod tests{
    use super::*;
    use crate::study_workspace::WorkspaceRights;
    use std::os::unix::fs::{DirBuilderExt,PermissionsExt,symlink};

    struct Fixture{_root:tempfile::TempDir,project:StudyProject,managed:PathBuf}
    impl Fixture{
        fn new()->Result<Self>{
            let root=tempfile::tempdir_in(std::env::current_dir()?)?;
            let library=root.path().join("library");litshop_core::Library::open(&library)?;
            let project=StudyProject::create(&root.path().join("projects"),&library,"Compiler review fixture","")?;
            let managed=root.path().join("ptc-runtime");
            fs::DirBuilder::new().mode(0o700).create(&managed)?;
            Ok(Self{_root:root,project,managed})
        }
        fn lease(&self)->Result<WorkspaceLease>{self.project.review_workspace()?.approve(true,WorkspaceRights::ALL)}
        fn write_slot(&self,name:&str,bytes:&[u8])->Result<PathBuf>{
            let target=self.managed.join(name);
            fs::DirBuilder::new().recursive(true).mode(0o700).create(target.parent().context("fixture parent")?)?;
            fs::write(&target,bytes)?;fs::set_permissions(&target,fs::Permissions::from_mode(0o700))?;
            Ok(target)
        }
        fn copy_slot(&self,name:&str,source:&Path)->Result<PathBuf>{
            ensure!(source.is_absolute(),"explicit trusted fixture path required");
            let target=self.managed.join(name);
            fs::DirBuilder::new().recursive(true).mode(0o700).create(target.parent().context("fixture parent")?)?;
            fs::copy(source,&target)?;fs::set_permissions(&target,fs::Permissions::from_mode(0o700))?;
            Ok(target)
        }
        fn review<'a>(&self,workspace:&'a WorkspaceLease,language:PtcLanguage,source:&[u8],guard:&ResultGuard)->Result<ManagedCompilerReview<'a>>{
            ManagedCompilerReview::prepare_at(&self.managed,&self.project,workspace,language,source,guard,&||true)
        }
    }
    // A deliberately unlaunchable ELF header fixture tests only the
    // identity/consent mechanism. Real interpreter checks below require
    // explicitly supplied genuine compiler installation fixtures.
    fn elf_header()->Vec<u8>{
        let mut bytes=vec![0u8;64];bytes[..4].copy_from_slice(b"\x7fELF");bytes[4]=2;bytes[5]=1;bytes[16]=3;
        let machine:u16=if cfg!(target_arch="x86_64"){62}else{183};bytes[18..20].copy_from_slice(&machine.to_le_bytes());bytes
    }
    const PY_SOURCE:&[u8]=b"from pathlib import Path\nPath('must-not-run').write_text('wrong')\ndef run(input,ctx): return input\n";
    #[test]
    fn managed_compiler_identity_consent_and_staleness_are_exact()->Result<()>{
        let f=Fixture::new()?;let ws=f.lease()?;let guard=ResultGuard::default();
        let review=||f.review(&ws,PtcLanguage::Python,PY_SOURCE,&guard);
        assert!(review().is_err());assert!(!f.managed.join(slot(PtcLanguage::Python)).exists());
        let program=f.write_slot(slot(PtcLanguage::Python),&elf_header())?;
        let first=review()?;let digest=first.summary().review_sha256.clone();
        let second=review()?;assert_ne!(digest,second.summary().review_sha256);
        assert_eq!(first.summary().executable_sha256,sha(&elf_header()));
        assert!(second.approve(true,&digest,&||true).is_err());
        assert!(first.approve(false,&digest,&||true).is_err());
        let r=review()?;let digest=r.summary().review_sha256.clone();
        assert!(r.approve(true,&digest,&||false).is_err());
        let r=review()?;let digest=r.summary().review_sha256.clone();
        let mut changed=elf_header();changed.push(1);fs::write(&program,&changed)?;
        assert!(r.approve(true,&digest,&||true).is_err());
        let r=review()?;let digest=r.summary().review_sha256.clone();
        fs::rename(&program,program.with_file_name("retained"))?;
        fs::write(&program,&changed)?;fs::set_permissions(&program,fs::Permissions::from_mode(0o700))?;
        assert!(r.approve(true,&digest,&||true).is_err());
        let r=review()?;let digest=r.summary().review_sha256.clone();
        guard.block();assert!(r.approve(true,&digest,&||true).is_err());
        let guard=ResultGuard::default();
        fs::rename(&program,program.with_file_name("retained2"))?;
        symlink("retained2",&program)?;
        assert!(f.review(&ws,PtcLanguage::Python,PY_SOURCE,&guard).is_err());
        // No tool or compiler installation was created by review, and no
        // program was started (the test header could not execute anyway).
        assert!(!f.project.workspace().join("tmp/must-not-run").exists());Ok(())
    }
    #[test]
    fn typescript_review_requires_all_exact_driver_pins_and_rejects_overlap()->Result<()>{
        for (name,pin) in TS_PINS{assert!(TS.contains(&format!("'{name}':'{pin}'")));}
        let f=Fixture::new()?;let ws=f.lease()?;let guard=ResultGuard::default();
        f.write_slot(slot(PtcLanguage::TypeScript),&elf_header())?;
        let source=b"export function run(input: string, ctx: ToolContext) { return input; }";
        assert!(f.review(&ws,PtcLanguage::TypeScript,source,&guard).is_err());
        for (name,_) in TS_PINS{f.write_slot(&format!("{TS_DIR}/{name}"),b"not pinned")?;}
        assert!(f.review(&ws,PtcLanguage::TypeScript,source,&guard).is_err());
        assert!(ManagedCompilerReview::prepare_at(f.project.workspace(),&f.project,&ws,PtcLanguage::Python,PY_SOURCE,&guard,&||true).is_err());
        Ok(())
    }
    fn approved_check(f:&Fixture,ws:&WorkspaceLease,language:PtcLanguage,source:&[u8])->Result<super::super::compile_receipt::CompileOnlyReceipt>{
        let guard=ResultGuard::default();let review=f.review(ws,language,source,&guard)?;
        let digest=review.summary().review_sha256.clone();
        review.approve(true,&digest,&||true)?.fixture_check_receipt(&||true)
    }
    #[test]
    #[ignore="Requires explicit trusted LITSHOP_TEST_PTC_PYTHON"]
    fn real_managed_python_fixed_driver_uses_held_compiler_and_scratch()->Result<()>{
        let f=Fixture::new()?;let ws=f.lease()?;
        let path=PathBuf::from(std::env::var_os("LITSHOP_TEST_PTC_PYTHON").context("trusted Python test fixture required")?);
        f.copy_slot(slot(PtcLanguage::Python),&path)?;
        let good=approved_check(&f,&ws,PtcLanguage::Python,PY_SOURCE)?;
        use super::super::compile_receipt::{CompileCheckStatus,FixedDiagnosticCode};
        assert!(good.reported_compiler().starts_with("py-")&&good.status()==CompileCheckStatus::Checked&&good.diagnostics().is_empty()&&good.emitted().is_none());
        let bad=approved_check(&f,&ws,PtcLanguage::Python,b"def run(input,ctx:\n")?;
        assert_eq!(bad.status(),CompileCheckStatus::Rejected);
        assert!(bad.diagnostics().iter().any(|issue|issue.code==FixedDiagnosticCode::PythonSyntax));
        assert!(!f.project.workspace().join("tmp/must-not-run").exists());
        assert_eq!(fs::read_dir(f.project.workspace().join("tmp"))?.count(),0);
        let guard=ResultGuard::default();let review=f.review(&ws,PtcLanguage::Python,PY_SOURCE,&guard)?;
        let digest=review.summary().review_sha256.clone();
        let admission=review.approve(true,&digest,&||true)?;
        fs::rename(f.project.workspace().join("tmp"),f.project.workspace().join("retained-tmp"))?;
        fs::DirBuilder::new().mode(0o700).create(f.project.workspace().join("tmp"))?;
        assert!(admission.fixture_check_receipt(&||true).is_err());
        Ok(())
    }
    #[test]
    fn compiler_filesystem_isolation_observation_is_not_a_launch_grant(){
        let observation=compiler_containment::file_isolation_observation();
        println!("Fixed compiler filesystem: {:?}; no installed allowlist / no production admission",observation);
        assert!(!crate::execution_availability::ExecutionAvailability::current_build().program_available());
        assert!(!crate::execution_availability::ExecutionAvailability::current_build().network_available());
        assert_eq!(crate::study_ptc_runtime::admission(),crate::study_ptc_runtime::Admission::Unavailable);
    }
    #[test]
    #[ignore="Requires explicit trusted LITSHOP_TEST_PTC_PYTHON; actual fixed interpreter containment probe"]
    fn real_fixed_python_fence_denies_socket_process_creation_and_reaps_cancel_deadline_output()->Result<()>{
        use compiler_containment::{ChildOutcome,PythonProbe,StopReason};
        let f=Fixture::new()?;let ws=f.lease()?;
        let path=PathBuf::from(std::env::var_os("LITSHOP_TEST_PTC_PYTHON").context("trusted Python test fixture required")?);
        f.copy_slot(slot(PtcLanguage::Python),&path)?;
        let guard=ResultGuard::default();
        let probe=|kind,timeout,cancel,limit|->Result<ChildOutcome>{
            let review=f.review(&ws,PtcLanguage::Python,PY_SOURCE,&guard)?;
            let digest=review.summary().review_sha256.clone();
            review.approve(true,&digest,&||true)?.fixture_probe(kind,timeout,cancel,limit)
        };
        let fence=probe(PythonProbe::Fence,Duration::from_secs(5),None,256)?;
        assert!(matches!(fence,ChildOutcome::Completed(bytes) if bytes.as_slice()==b"FIXED_PYTHON_FENCE_OK\n"));
        let cancelled=probe(PythonProbe::Wait,Duration::from_secs(5),Some(Duration::from_secs(1)),256)?;
        assert!(matches!(cancelled,ChildOutcome::Stopped{reason:StopReason::Cancelled,observed_bytes} if observed_bytes>0));
        let expired=probe(PythonProbe::Wait,Duration::from_secs(1),None,256)?;
        assert!(matches!(expired,ChildOutcome::Stopped{reason:StopReason::Deadline,observed_bytes} if observed_bytes>0));
        let oversized=probe(PythonProbe::ExcessOutput,Duration::from_secs(5),None,1024)?;
        assert!(matches!(oversized,ChildOutcome::Stopped{reason:StopReason::OutputLimit,observed_bytes} if observed_bytes<=1024));
        assert_eq!(fs::read_dir(f.project.workspace().join("tmp"))?.count(),0);
        Ok(())
    }
    #[test]
    #[ignore="Requires explicit trusted LITSHOP_TEST_PTC_NODE and LITSHOP_TEST_PTC_TS_LIB"]
    fn real_managed_typescript_fixed_driver_checks_pinned_library_without_running_source()->Result<()>{
        let f=Fixture::new()?;let ws=f.lease()?;
        let node=PathBuf::from(std::env::var_os("LITSHOP_TEST_PTC_NODE").context("trusted Node test fixture required")?);
        let lib=PathBuf::from(std::env::var_os("LITSHOP_TEST_PTC_TS_LIB").context("trusted TypeScript test fixture required")?);
        ensure!(lib.is_absolute(),"trusted TypeScript test fixture must be absolute");
        f.copy_slot(slot(PtcLanguage::TypeScript),&node)?;
        for (name,_) in TS_PINS{f.copy_slot(&format!("{TS_DIR}/{name}"),&lib.join(name))?;}
        let source=b"throw new Error('must not run'); export function run(input: string, ctx: ToolContext) { return input; }";
        let good=approved_check(&f,&ws,PtcLanguage::TypeScript,source)?;
        use super::super::compile_receipt::{CompileCheckStatus,FixedDiagnosticCode};
        assert_eq!(good.reported_compiler(),"ts-5.7.3");assert!(good.status()==CompileCheckStatus::Checked&&good.diagnostics().is_empty());
        assert!(good.emitted().is_some_and(|digest|digest.byte_count>0&&digest.sha256.len()==64));
        let bad=approved_check(&f,&ws,PtcLanguage::TypeScript,b"export function run(input: string, ctx: ToolContext) { const n: number = input; return n; }")?;
        assert_eq!(bad.status(),CompileCheckStatus::Rejected);
        assert!(bad.diagnostics().iter().any(|issue|issue.code==FixedDiagnosticCode::TypeScript(2322)));
        assert_eq!(fs::read_dir(f.project.workspace().join("tmp"))?.count(),0);
        let guard=ResultGuard::default();let r=f.review(&ws,PtcLanguage::TypeScript,source,&guard)?;
        let digest=r.summary().review_sha256.clone();
        let admission=r.approve(true,&digest,&||true)?;
        fs::write(f.managed.join(TS_DIR).join("lib.es5.d.ts"),b"tampered")?;
        assert!(admission.fixture_check_receipt(&||true).is_err());
        Ok(())
    }
}
