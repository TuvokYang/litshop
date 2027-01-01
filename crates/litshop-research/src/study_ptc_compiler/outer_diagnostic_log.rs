//! Test-only actual atomic outer diagnostic publication port. Synthetic
//! diagnostic fixtures remain visibly distinct. A joined fixture can use
//! an actual terminal fixed-driver receipt, never executable plugin source
//! or production compiler/worker admission.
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
        self.finish(bytes,current)
    }
    fn finish(self,bytes:Vec<u8>,current:&dyn Fn()->bool)->Result<OuterPtcDiagnosticPublication>{
        self.guard.check_bytes(&bytes)?;
        let Self{project,workspace,reader,observed,target,guard,expires,..}=self;
        let check=||{
            Self::revalidate_parts(&project,workspace,&reader,&observed,&guard,expires,current)?;
            guard.check_bytes(&bytes)?;Ok(())
        };
        reader.publish_diagnostic_target(target,&bytes,&check)
    }
}

#[cfg(any(target_arch="x86_64",target_arch="aarch64"))]
use super::{compile_receipt::{CompileCheckStatus,CompileOnlyReceipt},managed_compiler::{ManagedCompilerReview,ManagedCompilerSummary}};

/// Separate actual compiler fixture format. Source and decoded emitted
/// code never survive in the diagnostic. The log identifies exact terminal
/// check/review and package commitments rather than invented success.
#[cfg(any(target_arch="x86_64",target_arch="aarch64"))]
impl DiagnosticReview<'_>{
    fn revalidate_before_compiler(&self,current:&dyn Fn()->bool)->Result<()>{
        self.revalidate(current)?;
        // Proof of exact target vacancy and current directory identity is
        // separate from package/source identity. An intervening log change
        // denies before compiler launch, not just before publication.
        let named=self.reader.prepare_diagnostic_target(self.attempt)?;
        ensure!(named.stamp()==self.target.stamp(),"outer diagnostic target changed");
        self.revalidate(current)
    }
    fn encode_fixed_receipt(&self,review:&ManagedCompilerSummary,receipt:&CompileOnlyReceipt)->Result<Vec<u8>>{
        ensure!(receipt.matches_review(review)&&review.language==self.observed.language&&review.source_sha256==self.observed.source_sha256,
            "actual compiler receipt does not match the held outer package and reviewed compiler");
        receipt.validate_disclosure(&self.guard)?;
        let status=match receipt.status(){CompileCheckStatus::Checked=>"CHECK_OK",CompileCheckStatus::Rejected=>"CHECK_REJECTED"};
        let mut text=format!("LITSHOP_PTC_COMPILE_LOG_ACTUAL_FIXED_DRIVER_FIXTURE_V1\nattempt: {}\npackage-sha256: {}\nmanifest-sha256: {}\nsource-sha256: {}\ncompiler-review-sha256: {}\nexecutable-sha256: {}\ndriver-sha256: {}\ncompiler: {}\nstatus: {}\n",
            self.attempt,self.observed.package_sha256,self.observed.manifest_sha256,self.observed.source_sha256,
            review.review_sha256,review.executable_sha256,review.driver_sha256,receipt.reported_compiler(),status);
        if let Some(pin)=&review.pinned_library_sha256{text.push_str(&format!("pinned-library-sha256: {pin}\n"));}
        if let Some(output)=receipt.emitted(){text.push_str(&format!("emitted-sha256: {}\nemitted-bytes: {}\n",output.sha256,output.byte_count));}
        for issue in receipt.diagnostics(){text.push_str(&format!("{} {}:{}\n",issue.code.label(),issue.line,issue.column));}
        ensure!(!text.is_empty()&&text.len()<=MAX_LOG&&text.bytes().all(|b|b.is_ascii_alphanumeric()||b" _-:\n.".contains(&b)),
            "invalid bound actual compile diagnostic");
        self.guard.check_bytes(text.as_bytes())?;Ok(text.into_bytes())
    }
}

/// One joined, move-only test review for the actual selected outer package,
/// existing independently held inner workspace/tmp, managed fixed driver,
/// and single immutable log target. No raw interpreter path from authored
/// metadata; fixture supplies the private trusted slot explicitly.
#[cfg(any(target_arch="x86_64",target_arch="aarch64"))]
struct JoinedCompileReview<'a>{
    diagnostic:DiagnosticReview<'a>,compiler:ManagedCompilerReview<'a>,approval_sha256:String,
}
#[cfg(any(target_arch="x86_64",target_arch="aarch64"))]
struct JoinedCompileResult{
    /// A current metadata-only receipt; withheld if currentness/disclosure
    /// no longer permits showing it, even after the compiler did return.
    receipt:Option<CompileOnlyReceipt>,
    /// None is unconfirmed *no published record* (pre-link error); an
    /// observed link with uncertain verification retains the original
    /// PublicationUnconfirmed instead of implying retry. Neither state
    /// erases a real check, or grants another check.
    publication:Option<OuterPtcDiagnosticPublication>,
}
#[cfg(any(target_arch="x86_64",target_arch="aarch64"))]
impl<'a> JoinedCompileReview<'a>{
    fn prepare_fixture(managed:&std::path::Path,project:&StudyProject,workspace:&'a WorkspaceLease,id:&str,
        guard:&ResultGuard,current:&dyn Fn()->bool)->Result<Self>{
        let diagnostic=DiagnosticReview::prepare(project,workspace,id,guard,current)?;
        let selected=snapshot_from_members(id,|leaf,max|diagnostic.reader.read_member(leaf,max))?;
        diagnostic.revalidate_before_compiler(current)?;
        ensure!(selected.manifest.language==diagnostic.observed.language&&sha(&selected.metadata)==diagnostic.observed.manifest_sha256
            &&sha(&selected.src)==diagnostic.observed.source_sha256,"held package changed before compiler review");
        let live=||diagnostic.revalidate_before_compiler(current).is_ok();
        let compiler=ManagedCompilerReview::prepare_fixture_at(managed,project,workspace,diagnostic.observed.language,&selected.src,guard,&live)?;
        diagnostic.revalidate_before_compiler(current)?;
        let summary=compiler.summary();
        ensure!(summary.language==diagnostic.observed.language&&summary.source_sha256==diagnostic.observed.source_sha256,
            "joined compiler review changed");
        let approval_sha256=digest(&[b"litshop-joined-outer-fixed-compiler-fixture-v1",diagnostic.review_sha256.as_bytes(),summary.review_sha256.as_bytes(),
            diagnostic.observed.scope_observation_sha256.as_bytes()]);
        Ok(Self{diagnostic,compiler,approval_sha256})
    }
    fn run(self,approved:bool,approval_sha256:&str,current:&dyn Fn()->bool)->Result<JoinedCompileResult>{
        ensure!(approved&&approval_sha256==self.approval_sha256,"joined compiler fixture review declined or changed");
        let Self{diagnostic,compiler,..}=self;
        diagnostic.revalidate_before_compiler(current)?;
        let reviewed=compiler.summary();
        let summary=ManagedCompilerSummary{language:reviewed.language,executable_sha256:reviewed.executable_sha256.clone(),
            pinned_library_sha256:reviewed.pinned_library_sha256.clone(),source_sha256:reviewed.source_sha256.clone(),
            driver_sha256:reviewed.driver_sha256.clone(),review_sha256:reviewed.review_sha256.clone()};
        // This checks the actual held outer reader, project, workspace/tmp
        // proof and guard at compiler admission, Python IO/cancel boundary,
        // and when the exact fixed terminal report is returned. No compiler
        // starts from an inert DTO or the stale observation.
        let live=||diagnostic.revalidate_before_compiler(current).is_ok();
        let receipt=compiler.approve(true,&summary.review_sha256,&live)?.fixture_check_receipt(&live)?;
        diagnostic.revalidate_before_compiler(current)?;
        let bytes=diagnostic.encode_fixed_receipt(&summary,&receipt)?;
        let scope=diagnostic.observed.scope_observation_sha256.clone();let id=diagnostic.observed.tool_id.clone();
        let project=diagnostic.project.clone();let workspace=diagnostic.workspace;let guard=diagnostic.guard.clone();
        // Use the same verified atomic target port as the existing separate
        // synthetic fixture. An error is not a failed compiler; it is the
        // absence of a positively published log (no retry/replacement).
        let publication=diagnostic.finish(bytes,current).ok();
        // Reobserve only owner-held scope, no source body or code leaves;
        // after a revoked owner or changed source, withhold even metadata.
        let visible=observe_outer_ptc_package(&project,workspace,&id,&guard,current)
            .is_ok_and(|actual|actual.scope_observation_sha256==scope)&&receipt.validate_disclosure(&guard).is_ok()&&current();
        Ok(JoinedCompileResult{receipt:visible.then_some(receipt),publication})
    }
}

mod tests{
    use super::*;
    use crate::study_workspace::WorkspaceRights;
    use std::{fs,path::{Path,PathBuf},os::unix::fs::{DirBuilderExt,PermissionsExt,symlink},sync::atomic::{AtomicBool,Ordering}};
    const ID:&str="ptc_log_fixture";
    const SRC:&[u8]=b"def run(input,ctx): return input\n";
    const META:&[u8]=br#"{"schema":2,"id":"ptc_log_fixture","version":"1.0","language":"python","entry":"main.py","allowed_tools":[],"description":"Local test","input_schema":{"type":"object","properties":{},"required":[],"additionalProperties":false}}"#;
    struct Fixture{_root:tempfile::TempDir,project:StudyProject,package:PathBuf}
    impl Fixture{
        fn new()->Result<Self>{Self::new_members(META,"main.py",SRC)}
        fn new_members(manifest:&[u8],entry:&str,source:&[u8])->Result<Self>{
            let root=tempfile::tempdir_in(std::env::current_dir()?)?;
            let library=root.path().join("library");litshop_core::Library::open(&library)?;
            let project=StudyProject::create(&root.path().join("projects"),&library,"Outer diagnostic fixture","")?;
            let package=project.root().join(DIR).join(ID);
            private(&package)?;
            fs::write(package.join("manifest.json"),manifest)?;fs::write(package.join(entry),source)?;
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
    #[cfg(any(target_arch="x86_64",target_arch="aarch64"))]
    fn copy_fixture_slot(managed:&Path,relative:&str,source:&Path,max:u64)->Result<()>{
        ensure!(source.is_absolute(),"explicit trusted fixture member required");
        let meta=fs::metadata(source)?;
        ensure!(meta.is_file()&&meta.len()>0&&meta.len()<=max,"invalid trusted fixture member");
        let target=managed.join(relative);private(target.parent().ok_or_else(||anyhow::anyhow!("missing fixture slot parent"))?)?;
        ensure!(!target.exists(),"fixture slot already present");
        fs::copy(source,&target)?;fs::set_permissions(&target,fs::Permissions::from_mode(0o700))?;Ok(())
    }
    #[cfg(any(target_arch="x86_64",target_arch="aarch64"))]
    fn joined_review<'a>(f:&Fixture,ws:&'a WorkspaceLease,managed:&Path,guard:&ResultGuard)->Result<JoinedCompileReview<'a>>{
        JoinedCompileReview::prepare_fixture(managed,&f.project,ws,ID,guard,&||true)
    }
    #[cfg(any(target_arch="x86_64",target_arch="aarch64"))]
    fn actual_log_assertions(path:&Path,result:JoinedCompileResult,status:CompileCheckStatus,source:&[u8])->Result<Vec<u8>>{
        use anyhow::Context;
        let receipt=result.receipt.context("actual current fixed compiler receipt withheld")?;
        assert_eq!(receipt.status(),status);
        let bytes=fs::read(path)?;assert_eq!(result.publication,Some(OuterPtcDiagnosticPublication::Published{sha256:sha(&bytes)}));
        let text=std::str::from_utf8(&bytes)?;
        assert!(text.starts_with("LITSHOP_PTC_COMPILE_LOG_ACTUAL_FIXED_DRIVER_FIXTURE_V1\n"));
        assert!(text.contains(&format!("source-sha256: {}\n",sha(source))));
        assert!(text.contains(&format!("compiler: {}\n",receipt.reported_compiler())));
        assert!(!text.contains("must-not-run")&&!text.contains("must not run")&&!text.contains("/proc/self")&&!text.contains("def run")&&!text.contains("export function"));
        assert_eq!(receipt.diagnostics().is_empty(),status==CompileCheckStatus::Checked);
        assert!(text.contains(match status{CompileCheckStatus::Checked=>"status: CHECK_OK\n",CompileCheckStatus::Rejected=>"status: CHECK_REJECTED\n"}));
        for issue in receipt.diagnostics(){assert!(text.contains(&format!("{} {}:{}\n",issue.code.label(),issue.line,issue.column)));}
        if let Some(output)=receipt.emitted(){
            assert!(text.contains(&format!("emitted-sha256: {}\n",output.sha256)));
            assert!(text.contains(&format!("emitted-bytes: {}\n",output.byte_count)));
        }else{assert!(!text.contains("emitted-sha256:"));}
        assert!(bytes.len()<=4096);Ok(bytes)
    }
    #[cfg(any(target_arch="x86_64",target_arch="aarch64"))]
    #[test]
    #[ignore="Requires explicit trusted LITSHOP_TEST_PTC_PYTHON; fixed compile-only fixture, not executable PTC"]
    fn real_joined_python_fixed_receipt_publishes_exact_immutable_outer_log()->Result<()>{
        use anyhow::Context;
        const GOOD:&[u8]=b"from pathlib import Path\nPath('must-not-run').write_text('wrong')\ndef run(input,ctx): return input\n";
        const BAD:&[u8]=b"def run(input,ctx:\n";
        let f=Fixture::new_members(META,"main.py",GOOD)?;let ws=f.lease()?;
        let managed=f._root.path().join("ptc-runtime");private(&managed)?;
        let python=PathBuf::from(std::env::var_os("LITSHOP_TEST_PTC_PYTHON").context("trusted Python fixture required")?);
        copy_fixture_slot(&managed,"python/bin/python3",&python,256*1024*1024)?;
        let guard=ResultGuard::default();
        // Explicit owner denial, wrong review, source change and late log
        // namespace change are each tested against the same real preparation
        // path. None may publish diagnostics or run through the check gate.
        let decline=joined_review(&f,&ws,&managed,&guard)?;let digest=decline.approval_sha256.clone();
        assert!(decline.run(false,&digest,&||true).is_err());assert!(!f.package.join("log").exists());
        let stale=joined_review(&f,&ws,&managed,&guard)?;
        assert!(stale.run(true,&digest,&||true).is_err());
        let stale=joined_review(&f,&ws,&managed,&guard)?;let digest=stale.approval_sha256.clone();
        fs::write(f.package.join("main.py"),BAD)?;assert!(stale.run(true,&digest,&||true).is_err());
        fs::write(f.package.join("main.py"),GOOD)?;assert!(!f.package.join("log").exists());
        let stale=joined_review(&f,&ws,&managed,&guard)?;let digest=stale.approval_sha256.clone();
        private(&f.package.join("log"))?;fs::write(f.package.join("log/owner-retained"),b"owner data")?;
        assert!(stale.run(true,&digest,&||true).is_err());
        assert_eq!(fs::read(f.package.join("log/owner-retained"))?,b"owner data");
        let declined=joined_review(&f,&ws,&managed,&guard)?;let digest=declined.approval_sha256.clone();
        assert!(declined.run(true,&digest,&||false).is_err());
        // A real reviewed fixed parser/compiler now returns its actual
        // metadata receipt. It cannot evaluate the top-level source sentinel.
        let checked=joined_review(&f,&ws,&managed,&guard)?;let path=f.project.root().join(checked.diagnostic.relative_path());
        let digest=checked.approval_sha256.clone();let result=checked.run(true,&digest,&||true)?;
        let first=actual_log_assertions(&path,result,CompileCheckStatus::Checked,GOOD)?;
        assert_eq!(fs::read(f.package.join("main.py"))?,GOOD);assert_eq!(fs::read(f.package.join("manifest.json"))?,META);
        assert_eq!(fs::read_dir(f.project.workspace().join("tmp"))?.count(),0);
        // Change authored source deliberately in this disposable fixture;
        // a fresh exact review produces real syntax diagnostics, not a
        // synthetic rejection, and retains the previous immutable log.
        fs::write(f.package.join("main.py"),BAD)?;
        let rejected=joined_review(&f,&ws,&managed,&guard)?;let rejected_path=f.project.root().join(rejected.diagnostic.relative_path());
        let digest=rejected.approval_sha256.clone();let result=rejected.run(true,&digest,&||true)?;
        assert!(result.receipt.as_ref().is_some_and(|r|r.diagnostics().iter().any(|d|d.code==super::super::compile_receipt::FixedDiagnosticCode::PythonSyntax)));
        let second=actual_log_assertions(&rejected_path,result,CompileCheckStatus::Rejected,BAD)?;
        assert_ne!(path,rejected_path);assert_eq!(fs::read(&path)?,first);assert_eq!(fs::read(&rejected_path)?,second);
        // Actual terminal check followed by a real name publication whose
        // final currentness is lost. Never turn it into a retry or erase
        // the published bytes; withhold the receipt from a departed owner.
        let uncertain=joined_review(&f,&ws,&managed,&guard)?;let uncertain_path=f.project.root().join(uncertain.diagnostic.relative_path());
        let digest=uncertain.approval_sha256.clone();
        let uncertain=uncertain.run(true,&digest,&||!uncertain_path.exists())?;
        assert!(uncertain.receipt.is_none());assert_eq!(uncertain.publication,Some(OuterPtcDiagnosticPublication::PublicationUnconfirmed));
        let text=fs::read_to_string(&uncertain_path)?;assert!(text.starts_with("LITSHOP_PTC_COMPILE_LOG_ACTUAL_FIXED_DRIVER_FIXTURE_V1\n")&&text.contains("status: CHECK_REJECTED\n"));
        assert_eq!(fs::read_dir(f.package.join("log"))?.count(),4);
        assert_eq!(fs::read(&path)?,first);assert_eq!(fs::read(&rejected_path)?,second);
        assert_eq!(fs::read(f.package.join("main.py"))?,BAD);assert_eq!(fs::read(f.package.join("manifest.json"))?,META);
        assert_eq!(fs::read(f.package.join("log/owner-retained"))?,b"owner data");
        assert!(!f.project.workspace().join(DIR).join(ID).exists());assert_eq!(fs::read_dir(f.project.workspace().join("tmp"))?.count(),0);
        assert!(!crate::execution_availability::ExecutionAvailability::current_build().program_available());
        assert_eq!(crate::study_ptc_runtime::admission(),crate::study_ptc_runtime::Admission::Unavailable);Ok(())
    }
    #[cfg(any(target_arch="x86_64",target_arch="aarch64"))]
    #[test]
    #[ignore="Requires trusted LITSHOP_TEST_PTC_NODE and LITSHOP_TEST_PTC_TS_LIB; current fixed-driver test only, no Node sandbox or plugin activation"]
    fn real_joined_typescript_fixed_receipt_publishes_exact_immutable_outer_log()->Result<()>{
        use anyhow::Context;
        const MANIFEST:&[u8]=br#"{"schema":2,"id":"ptc_log_fixture","version":"1.0","language":"typescript","entry":"index.ts","allowed_tools":[],"description":"Local test","input_schema":{"type":"object","properties":{"value":{"type":"string","maxLength":128}},"required":["value"],"additionalProperties":false}}"#;
        const GOOD:&[u8]=b"throw new Error('must not run'); export function run(input: {value: string}, ctx: ToolContext) { return input; }";
        const BAD:&[u8]=b"export function run(input: {value: string}, ctx: ToolContext) { const n: number = input.value; return n; }";
        let f=Fixture::new_members(MANIFEST,"index.ts",GOOD)?;let ws=f.lease()?;
        let managed=f._root.path().join("ptc-runtime");private(&managed)?;
        let node=PathBuf::from(std::env::var_os("LITSHOP_TEST_PTC_NODE").context("trusted Node fixture required")?);
        let lib=PathBuf::from(std::env::var_os("LITSHOP_TEST_PTC_TS_LIB").context("trusted TypeScript 5.7.3 fixture required")?);
        ensure!(lib.is_absolute(),"trusted TypeScript library fixture required");
        copy_fixture_slot(&managed,"node/bin/node",&node,256*1024*1024)?;
        for name in ["typescript.js","lib.es5.d.ts","lib.es2015.promise.d.ts","lib.decorators.d.ts","lib.decorators.legacy.d.ts"]{
            copy_fixture_slot(&managed,&format!("typescript-5.7.3/lib/{name}"),&lib.join(name),10*1024*1024)?;
        }
        let guard=ResultGuard::default();
        let checked=joined_review(&f,&ws,&managed,&guard)?;let path=f.project.root().join(checked.diagnostic.relative_path());
        let digest=checked.approval_sha256.clone();let result=checked.run(true,&digest,&||true)?;
        assert!(result.receipt.as_ref().is_some_and(|r|r.reported_compiler()=="ts-5.7.3"&&r.emitted().is_some_and(|d|d.byte_count>0)));
        let first=actual_log_assertions(&path,result,CompileCheckStatus::Checked,GOOD)?;
        assert_eq!(fs::read(f.package.join("index.ts"))?,GOOD);
        fs::write(f.package.join("index.ts"),BAD)?;
        let rejected=joined_review(&f,&ws,&managed,&guard)?;let rejected_path=f.project.root().join(rejected.diagnostic.relative_path());
        let digest=rejected.approval_sha256.clone();let result=rejected.run(true,&digest,&||true)?;
        assert!(result.receipt.as_ref().is_some_and(|r|r.diagnostics().iter().any(|d|d.code==super::super::compile_receipt::FixedDiagnosticCode::TypeScript(2322))));
        actual_log_assertions(&rejected_path,result,CompileCheckStatus::Rejected,BAD)?;
        assert_ne!(path,rejected_path);assert_eq!(fs::read(path)?,first);
        assert_eq!(fs::read(f.package.join("index.ts"))?,BAD);assert_eq!(fs::read(f.package.join("manifest.json"))?,MANIFEST);
        assert_eq!(fs::read_dir(f.package.join("log"))?.count(),2);
        assert!(!f.project.workspace().join(DIR).join(ID).exists());assert_eq!(fs::read_dir(f.project.workspace().join("tmp"))?.count(),0);
        assert_eq!(crate::study_ptc_runtime::admission(),crate::study_ptc_runtime::Admission::Unavailable);Ok(())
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
