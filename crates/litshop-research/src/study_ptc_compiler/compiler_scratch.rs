//! Linux-only exact compiler working-directory preparation. This module
//! supplies no interpreter identity, process authority, containment, tool
//! grant, or public launch route. A future production compiler must consume
//! its own reviewed fixed-driver/toolchain admission before spawning.
use crate::study_workspace::{TemporaryDirectoryProof,WorkspaceLease};
use anyhow::{ensure,Result};
use std::{fs::File,io,os::unix::{fs::MetadataExt,io::AsRawFd,process::CommandExt},path::Path,process::Command};

/// The original workspace lease, current scratch proof and process-local
/// directory handle travel together. Nothing serializable or model-visible.
#[allow(dead_code)]
pub(super) struct CompilerScratch<'a>{
    workspace:&'a WorkspaceLease,
    proof:TemporaryDirectoryProof,
    directory:File,
}
#[allow(dead_code)]
impl<'a> CompilerScratch<'a>{
    pub(super) fn prepare(workspace:&'a WorkspaceLease,proof:TemporaryDirectoryProof)->Result<Self>{
        let directory=workspace.ptc_compiler_temporary_handle(&proof)?;
        let value=Self{workspace,proof,directory};value.revalidate()?;Ok(value)
    }
    pub(super) fn revalidate(&self)->Result<()>{
        // The fresh handle independently checks the held lease, private
        // directory and exact identity; do not use a pathname after that.
        let current=self.workspace.ptc_compiler_temporary_handle(&self.proof)?;
        let a=current.metadata()?;let b=self.directory.metadata()?;
        ensure!(a.dev()==b.dev()&&a.ino()==b.ino(),"compiler scratch changed");
        Ok(())
    }
    pub(super) fn bind(self,mut command:Command)->Result<ScratchBoundCommand<'a>>{
        // Only a fixed host command may enter this private seam. Absolute
        // spelling itself is not an interpreter identity/trust proof.
        ensure!(Path::new(command.get_program()).is_absolute()&&command.get_current_dir().is_none(),
            "compiler command requires explicit program and no alternate working directory");
        self.revalidate()?;
        let held=self.directory.try_clone()?;
        // SAFETY: the closure retains its own CLOEXEC directory FD. The
        // sole post-fork operation is POSIX async-signal-safe fchdir, with
        // errno on failure. No pathname lookup, allocation, lock, FS
        // mutation or Rust user callback in the child. The FD is closed by
        // exec, and no process-wide parent CWD change takes place.
        unsafe{command.pre_exec(move||{
            if libc::fchdir(held.as_raw_fd())==0{Ok(())}else{Err(io::Error::last_os_error())}
        });}
        self.revalidate()?;
        Ok(ScratchBoundCommand{scratch:self,command})
    }
}

/// Move-only prepared command. No production spawn method: the future
/// fixed-driver compiler must first supply actual managed toolchain review
/// and explicit owner approval. A directory proof alone grants no process.
#[allow(dead_code)]
pub(super) struct ScratchBoundCommand<'a>{scratch:CompilerScratch<'a>,command:Command}
impl ScratchBoundCommand<'_>{
    // A deliberately test-only controlled executable; the fixture is a real
    // re-entry of this test binary, not a simulated CWD or production route.
    #[cfg(test)]
    fn fixture_output(mut self,approved:bool,current:&dyn Fn()->bool)->Result<std::process::Output>{
        ensure!(approved&&current(),"compiler fixture not approved");
        self.scratch.revalidate()?;
        ensure!(current(),"compiler fixture review revoked");
        Ok(self.command.output()?)
    }
    // Private controlled compiler fixture. A production owner endpoint is
    // deliberately absent until an exact package/log review is consumed.
    #[cfg(test)]
    pub(super) fn fixture_spawn(mut self,current:&dyn Fn()->bool)->Result<std::process::Child>{
        ensure!(current(),"compiler fixture review unavailable");
        self.scratch.revalidate()?;
        ensure!(current(),"compiler fixture review revoked");
        Ok(self.command.spawn()?)
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    use crate::study_workspace::{WorkspaceRights,WorkspaceRootReview};
    use std::{fs,os::unix::fs::{DirBuilderExt,symlink},path::PathBuf};
    use uuid::Uuid;
    const PROBE:&str="LITSHOP_PTC_SCRATCH_FIXTURE";
    struct Fixture{_root:tempfile::TempDir,workspace:PathBuf,library:PathBuf,id:Uuid}
    impl Fixture{
        fn new()->Result<Self>{
            let root=tempfile::tempdir_in(std::env::current_dir()?)?;
            let workspace=root.path().join("work");let library=root.path().join("library");
            for p in [&workspace,&library]{fs::DirBuilder::new().mode(0o700).create(p)?;}
            Ok(Self{_root:root,workspace,library,id:Uuid::new_v4()})
        }
        fn lease(&self)->Result<WorkspaceLease>{
            WorkspaceRootReview::new(self.id,&self.workspace,&self.library)?.approve(true,WorkspaceRights::ALL)
        }
    }
    fn probe(workspace:&Path)->Result<Command>{
        let expected=fs::metadata(workspace.join("tmp"))?;
        let mut c=Command::new(std::env::current_exe()?);
        c.args(["--exact","study_ptc_compiler::compiler_scratch::tests::controlled_probe","--ignored","--nocapture"])
            .env(PROBE,format!("{}:{}",expected.dev(),expected.ino()));
        Ok(c)
    }
    #[test]
    #[ignore="Only launched by exact scratch controlled subprocess fixture"]
    fn controlled_probe()->Result<()>{
        // Full --include-ignored suites may also encounter this fixture
        // entry directly; only the parent provides the expected identity.
        let Ok(expected)=std::env::var(PROBE) else{return Ok(())};
        let actual=fs::metadata(".")?;
        ensure!(expected==format!("{}:{}",actual.dev(),actual.ino()),"child did not enter the held scratch directory");
        println!("PTC_SCRATCH_PROBE_OK");Ok(())
    }
    #[test]
    fn exact_held_scratch_is_real_child_cwd_and_not_parent_cwd()->Result<()>{
        let f=Fixture::new()?;let ws=f.lease()?;
        let proof=ws.prepare_temporary_directory(true,&||true)?;
        let parent=std::env::current_dir()?;
        let sentinel=f.workspace.join("tmp/untouched.txt");
        fs::write(&sentinel,b"retain exact scratch contents")?;
        let bound=CompilerScratch::prepare(&ws,proof)?.bind(probe(&f.workspace)?)?;
        let output=bound.fixture_output(true,&||true)?;
        ensure!(output.status.success()&&String::from_utf8_lossy(&output.stdout).contains("PTC_SCRATCH_PROBE_OK"),
            "controlled scratch subprocess did not prove expected identity");
        assert_eq!(std::env::current_dir()?,parent);
        assert_eq!(fs::read(sentinel)?,b"retain exact scratch contents");
        assert_eq!(fs::read_dir(f.workspace.join("tmp"))?.count(),1);
        Ok(())
    }
    #[test]
    fn absent_foreign_replaced_revoked_and_declined_scratch_are_denied()->Result<()>{
        let f=Fixture::new()?;let ws=f.lease()?;
        assert!(ws.temporary_directory_proof().is_err());assert!(!f.workspace.join("tmp").exists());
        let other=Fixture::new()?;let foreign=other.lease()?;
        let proof=foreign.prepare_temporary_directory(true,&||true)?;
        assert!(CompilerScratch::prepare(&ws,proof).is_err());
        let make=||CompilerScratch::prepare(&ws,ws.temporary_directory_proof()?);
        ws.prepare_temporary_directory(true,&||true)?;
        let mut wrong=probe(&f.workspace)?;wrong.current_dir(&f.library);
        assert!(make()?.bind(wrong).is_err());
        assert!(make()?.bind(Command::new("not-an-absolute-program")).is_err());
        assert!(make()?.bind(probe(&f.workspace)?)?.fixture_output(false,&||true).is_err());
        assert!(make()?.bind(probe(&f.workspace)?)?.fixture_output(true,&||false).is_err());
        let bound=make()?.bind(probe(&f.workspace)?)?;
        let old=f.workspace.join("retained-tmp");
        fs::rename(f.workspace.join("tmp"),&old)?;
        fs::DirBuilder::new().mode(0o700).create(f.workspace.join("tmp"))?;
        assert!(bound.fixture_output(true,&||true).is_err());
        // An independently approved new proof may bind this replacement,
        // but the original proof must never follow a symlink or another
        // directory. No fixture attempts to remove user data.
        let bound=make()?.bind(probe(&f.workspace)?)?;
        fs::rename(f.workspace.join("tmp"),f.workspace.join("retained-new-tmp"))?;
        symlink(&f.library,f.workspace.join("tmp"))?;
        assert!(bound.fixture_output(true,&||true).is_err());
        assert!(ws.temporary_directory_proof().is_err());
        assert_eq!(fs::read_dir(&f.library)?.count(),0);
        let bound=CompilerScratch::prepare(&foreign,foreign.temporary_directory_proof()?)?
            .bind(probe(&other.workspace)?)?;
        foreign.revoke();
        assert!(bound.fixture_output(true,&||true).is_err());
        Ok(())
    }
}
