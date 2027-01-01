//! Test-only actual atomic outer diagnostic publication port. The synthetic
//! diagnostic fixture is not a successful compiler receipt. Production must
//! consume its actual held compiler outcome and native owner review first.
use super::{digest,snapshot_from_members,observe_outer_ptc_package,OuterPtcPackageObservation,DIR};
use crate::{study_project::StudyProject,study_workspace::{OuterPtcPackageRead,OuterPtcDiagnosticTarget,OuterPtcDiagnosticPublication,WorkspaceLease}};
use anyhow::{ensure,Result};
use litshop_plugins::execution_result_guard::ResultGuard;
use sha2::{Digest,Sha256};
use std::time::{Duration,Instant};
use uuid::Uuid;

const TTL:Duration=Duration::from_secs(120);
const MAX_LOG:usize=4096;
fn sha(bytes:&[u8])->String{format!("{:x}",Sha256::digest(bytes))}
#[derive(Clone,Copy)]
enum FixtureStatus{Checked,Rejected,CompilerFailed}
struct FixtureIssue{code:String,line:u32,column:u32}
struct FixtureDiagnostic{status:FixtureStatus,issues:Vec<FixtureIssue>}
impl FixtureDiagnostic{
    fn encode(&self,attempt:Uuid,observed:&OuterPtcPackageObservation)->Result<Vec<u8>>{
        ensure!(self.issues.len()<=20&&matches!(self.status,FixtureStatus::Rejected)==!self.issues.is_empty(),"invalid fixture diagnostic outcome");
        let status=match self.status{FixtureStatus::Checked=>"CHECK_OK",FixtureStatus::Rejected=>"CHECK_REJECTED",FixtureStatus::CompilerFailed=>"COMPILER_FAILED"};
        let mut text=format!("LITSHOP_PTC_COMPILE_LOG_FIXTURE_V1\nattempt: {attempt}\npackage-sha256: {}\nmanifest-sha256: {}\nsource-sha256: {}\nstatus: {status}\n",
            observed.package_sha256,observed.manifest_sha256,observed.source_sha256);
        for issue in &self.issues{
            let valid=matches!(issue.code.as_str(),"ENTRY"|"PY_SYNTAX"|"TS_DIRECTIVE")||
                issue.code.strip_prefix("TS").is_some_and(|rest|!rest.is_empty()&&rest.len()<=6&&rest.bytes().all(|b|b.is_ascii_digit()));
            ensure!(valid&&issue.line>0&&issue.column>0,"invalid fixed compiler diagnostic");
            text.push_str(&format!("{} {}:{}\n",issue.code,issue.line,issue.column));
        }
        ensure!(text.len()<=MAX_LOG,"compile diagnostic exceeds bound");Ok(text.into_bytes())
    }
}
/// Exact, move-only review retains the actual outer reader and existing
/// workspace lease; no source or output root is chosen by a tool/model.
struct DiagnosticReview<'a>{
    project:StudyProject,workspace:&'a WorkspaceLease,reader:OuterPtcPackageRead,
    observed:OuterPtcPackageObservation,attempt:Uuid,target:OuterPtcDiagnosticTarget,
    guard:ResultGuard,expires:Instant,review_sha256:String,
}
impl<'a> DiagnosticReview<'a>{
    fn prepare(project:&StudyProject,workspace:&'a WorkspaceLease,id:&str,guard:&ResultGuard,current:&dyn Fn()->bool)->Result<Self>{
        Self::prepare_attempt(project,workspace,id,guard,current,Uuid::new_v4())
    }
    // Exact nonce injection is exclusively for controlled collision tests.
    fn prepare_attempt(project:&StudyProject,workspace:&'a WorkspaceLease,id:&str,guard:&ResultGuard,current:&dyn Fn()->bool,attempt:Uuid)->Result<Self>{
        let expires=Instant::now()+TTL;
        let observed=observe_outer_ptc_package(project,workspace,id,guard,current)?;
        let reader=OuterPtcPackageRead::open(project,id)?;
        let target=reader.prepare_diagnostic_target(attempt)?;
        let review_sha256=digest(&[b"litshop-outer-ptc-diagnostic-fixture-review-v1",attempt.as_bytes(),
            observed.scope_observation_sha256.as_bytes(),target.stamp().as_bytes()]);
        let review=Self{project:project.clone(),workspace,reader,observed,attempt,target,guard:guard.clone(),expires,review_sha256};
        review.revalidate(current)?;Ok(review)
    }
    fn relative_path(&self)->String{format!("{DIR}/{}/log/compile-{}.log",self.observed.tool_id,self.attempt)}
    fn revalidate_parts(project:&StudyProject,workspace:&WorkspaceLease,reader:&OuterPtcPackageRead,observed:&OuterPtcPackageObservation,
        guard:&ResultGuard,expires:Instant,current:&dyn Fn()->bool)->Result<()>{
        let live=||current()&&Instant::now()<expires;
        ensure!(live(),"outer diagnostic review unavailable");
        reader.revalidate()?;
        let latest=observe_outer_ptc_package(project,workspace,&observed.tool_id,guard,&live)?;
        ensure!(latest.scope_observation_sha256==observed.scope_observation_sha256&&latest.package_sha256==observed.package_sha256
            &&latest.manifest_sha256==observed.manifest_sha256&&latest.source_sha256==observed.source_sha256,
            "outer diagnostic review changed");
        // Independently compare the observed bytes and the actual held
        // outer reader. The inert public inspection DTO is not authority.
        let selected=snapshot_from_members(&observed.tool_id,|leaf,max|reader.read_member(leaf,max))?;
        let scope=project.snapshot()?;let project_id=Uuid::parse_str(&scope.id)?;
        let stamp=reader.scope_stamp()?;
        let source_relative=format!("{DIR}/{}/{}",observed.tool_id,selected.manifest.entry);
        let manifest_relative=format!("{DIR}/{}/manifest.json",observed.tool_id);
        let package=digest(&[b"litshop-outer-ptc-package-v1",project_id.as_bytes(),stamp.as_bytes(),manifest_relative.as_bytes(),
            &selected.metadata,source_relative.as_bytes(),&selected.src]);
        guard.check_bytes(&selected.metadata)?;guard.check_bytes(&selected.src)?;
        ensure!(package==observed.package_sha256&&sha(&selected.metadata)==observed.manifest_sha256&&sha(&selected.src)==observed.source_sha256
            &&scope.generation==observed.project_generation&&live(),"held outer diagnostic package changed");
        observed.validate_disclosure(guard)?;Ok(())
    }
    fn revalidate(&self,current:&dyn Fn()->bool)->Result<()>{
        Self::revalidate_parts(&self.project,self.workspace,&self.reader,&self.observed,&self.guard,self.expires,current)
    }
    fn publish(self,approved:bool,review_sha256:&str,diagnostic:FixtureDiagnostic,current:&dyn Fn()->bool)->Result<OuterPtcDiagnosticPublication>{
        ensure!(approved&&review_sha256==self.review_sha256,"outer diagnostic review declined or changed");
        self.revalidate(current)?;
        let bytes=diagnostic.encode(self.attempt,&self.observed)?;
        self.guard.check_bytes(&bytes)?;
        let Self{project,workspace,reader,observed,target,guard,expires,..}=self;
        let check=||{
            Self::revalidate_parts(&project,workspace,&reader,&observed,&guard,expires,current)?;
            guard.check_bytes(&bytes)?;Ok(())
        };
        reader.publish_diagnostic_target(target,&bytes,&check)
    }
}

mod tests{
    use super::*;
    use crate::study_workspace::WorkspaceRights;
    use std::{fs,path::{Path,PathBuf},os::unix::fs::{DirBuilderExt,symlink},sync::atomic::{AtomicBool,Ordering}};
    const ID:&str="ptc_log_fixture";
    const SRC:&[u8]=b"def run(input,ctx): return input\n";
    const META:&[u8]=br#"{"schema":2,"id":"ptc_log_fixture","version":"1.0","language":"python","entry":"main.py","allowed_tools":[],"description":"Local test","input_schema":{"type":"object","properties":{},"required":[],"additionalProperties":false}}"#;
    struct Fixture{_root:tempfile::TempDir,project:StudyProject,package:PathBuf}
    impl Fixture{
        fn new()->Result<Self>{
            let root=tempfile::tempdir_in(std::env::current_dir()?)?;
            let library=root.path().join("library");litshop_core::Library::open(&library)?;
            let project=StudyProject::create(&root.path().join("projects"),&library,"Outer diagnostic fixture","")?;
            let package=project.root().join(DIR).join(ID);
            private(&package)?;
            fs::write(package.join("manifest.json"),META)?;fs::write(package.join("main.py"),SRC)?;
            Ok(Self{_root:root,project,package})
        }
        fn lease(&self)->Result<WorkspaceLease>{self.project.review_workspace()?.approve(true,WorkspaceRights::READ_ONLY)}
        fn review<'a>(&self,ws:&'a WorkspaceLease,guard:&ResultGuard)->Result<DiagnosticReview<'a>>{
            DiagnosticReview::prepare(&self.project,ws,ID,guard,&||true)
        }
        fn unchanged(&self)->Result<()>{
            assert_eq!(fs::read(self.package.join("manifest.json"))?,META);
            assert_eq!(fs::read(self.package.join("main.py"))?,SRC);
            assert!(!self.project.workspace().join(DIR).join(ID).exists());Ok(())
        }
    }
    fn private(path:&Path)->Result<()>{fs::DirBuilder::new().recursive(true).mode(0o700).create(path)?;Ok(())}
    fn checked()->FixtureDiagnostic{FixtureDiagnostic{status:FixtureStatus::Checked,issues:vec![]}}
    fn rejected()->FixtureDiagnostic{FixtureDiagnostic{status:FixtureStatus::Rejected,issues:vec![FixtureIssue{code:"TS2322".into(),line:2,column:3}]}}
    fn apply(review:DiagnosticReview<'_>,diagnostic:FixtureDiagnostic)->Result<OuterPtcDiagnosticPublication>{
        let digest=review.review_sha256.clone();review.publish(true,&digest,diagnostic,&||true)
    }
    #[test]
    fn immutable_outer_logs_publish_exact_bytes_without_inner_or_named_temp()->Result<()>{
        let f=Fixture::new()?;let ws=f.lease()?;let guard=ResultGuard::default();
        let first=f.review(&ws,&guard)?;
        let path=f.project.root().join(first.relative_path());
        let expected=checked().encode(first.attempt,&first.observed)?;
        assert!(!f.package.join("log").exists());
        assert_eq!(apply(first,checked())?,OuterPtcDiagnosticPublication::Published{sha256:sha(&expected)});
        assert_eq!(fs::read(&path)?,expected);
        let second=f.review(&ws,&guard)?;let second_path=f.project.root().join(second.relative_path());
        let second_bytes=rejected().encode(second.attempt,&second.observed)?;
        assert_ne!(path,second_path);assert_eq!(apply(second,rejected())?,OuterPtcDiagnosticPublication::Published{sha256:sha(&second_bytes)});
        assert_eq!(fs::read(&path)?,expected);assert_eq!(fs::read(second_path)?,second_bytes);
        assert_eq!(fs::read_dir(f.package.join("log"))?.count(),2);
        assert_eq!(fs::read_dir(f.project.workspace().join("tmp"))?.count(),0);f.unchanged()
    }
    #[test]
    fn decline_stale_source_and_unrecognized_diagnostics_are_inert()->Result<()>{
        let f=Fixture::new()?;let ws=f.lease()?;let guard=ResultGuard::default();
        let first=f.review(&ws,&guard)?;let digest=first.review_sha256.clone();
        assert!(first.publish(false,&digest,checked(),&||true).is_err());
        let first=f.review(&ws,&guard)?;let digest=first.review_sha256.clone();
        assert!(first.publish(true,&digest,checked(),&||false).is_err());
        let first=f.review(&ws,&guard)?;
        assert!(apply(first,FixtureDiagnostic{status:FixtureStatus::Rejected,issues:vec![FixtureIssue{code:"RAW_SECRET".into(),line:1,column:1}]}).is_err());
        let first=f.review(&ws,&guard)?;
        fs::write(f.package.join("main.py"),b"def run(input,ctx): return None\n")?;
        assert!(apply(first,checked()).is_err());assert!(!f.package.join("log").exists());
        fs::write(f.package.join("main.py"),SRC)?;
        let first=f.review(&ws,&guard)?;guard.block();
        assert!(apply(first,checked()).is_err());assert!(!f.package.join("log").exists());f.unchanged()
    }
    #[test]
    fn symlink_replaced_log_and_attempt_collision_never_displace_files()->Result<()>{
        let f=Fixture::new()?;let ws=f.lease()?;let guard=ResultGuard::default();
        let outside=f._root.path().join("outside");private(&outside)?;
        fs::write(outside.join("sentinel"),b"outside")?;
        symlink(&outside,f.package.join("log"))?;
        assert!(f.review(&ws,&guard).is_err());fs::remove_file(f.package.join("log"))?;
        let reviewed=f.review(&ws,&guard)?;
        private(&f.package.join("log"))?;fs::write(f.package.join("log/retained"),b"owner file")?;
        assert!(apply(reviewed,checked()).is_err());
        let reviewed=f.review(&ws,&guard)?;
        fs::rename(f.package.join("log"),f.package.join("old-log"))?;private(&f.package.join("log"))?;
        assert!(apply(reviewed,checked()).is_err());
        assert_eq!(fs::read(f.package.join("old-log/retained"))?,b"owner file");
        let attempt=Uuid::new_v4();
        let first=DiagnosticReview::prepare_attempt(&f.project,&ws,ID,&guard,&||true,attempt)?;
        let path=f.project.root().join(first.relative_path());
        fs::write(&path,b"unknown colliding file")?;
        assert!(apply(first,checked()).is_err());assert_eq!(fs::read(path)?,b"unknown colliding file");
        assert!(DiagnosticReview::prepare_attempt(&f.project,&ws,ID,&guard,&||true,attempt).is_err());
        assert_eq!(fs::read(outside.join("sentinel"))?,b"outside");
        let reviewed=f.review(&ws,&guard)?;
        let retained=f.package.with_file_name("retained-package");
        fs::rename(&f.package,&retained)?;private(&f.package)?;
        fs::write(f.package.join("manifest.json"),META)?;fs::write(f.package.join("main.py"),SRC)?;
        assert!(apply(reviewed,checked()).is_err());
        assert!(!f.package.join("log").exists());
        assert_eq!(fs::read(retained.join("old-log/retained"))?,b"owner file");f.unchanged()
    }
    #[test]
    fn published_but_owner_invalidated_returns_unconfirmed_and_preserves_record()->Result<()>{
        let f=Fixture::new()?;let ws=f.lease()?;let guard=ResultGuard::default();let r=f.review(&ws,&guard)?;
        let path=f.project.root().join(r.relative_path());let digest=r.review_sha256.clone();
        let diagnostic=FixtureDiagnostic{status:FixtureStatus::CompilerFailed,issues:vec![]};
        let expected=diagnostic.encode(r.attempt,&r.observed)?;
        let observed_link=AtomicBool::new(false);
        let current=||{
            if path.exists(){observed_link.store(true,Ordering::Release);false}else{true}
        };
        assert_eq!(r.publish(true,&digest,diagnostic,&current)?,OuterPtcDiagnosticPublication::PublicationUnconfirmed);
        assert!(observed_link.load(Ordering::Acquire));assert_eq!(fs::read(path)?,expected);
        assert_eq!(fs::read_dir(f.package.join("log"))?.count(),1);f.unchanged()
    }
    #[test]
    fn full_diagnostic_directory_denies_after_bounded_scan_and_preserves_unclassified_entries()->Result<()>{
        let f=Fixture::new()?;let ws=f.lease()?;let guard=ResultGuard::default();
        let log=f.package.join("log");private(&log)?;
        for i in 0..256{fs::write(log.join(format!("existing-{i:03}")),b"retain")?;}
        assert!(f.review(&ws,&guard).is_err());
        assert_eq!(fs::read_dir(&log)?.count(),256);assert_eq!(fs::read(log.join("existing-000"))?,b"retain");f.unchanged()
    }
}
