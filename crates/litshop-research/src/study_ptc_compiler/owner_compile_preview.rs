//! Host-reviewed package inspection only. No production toolchain witness,
//! compiler launch, diagnostic write, executable registration or sandbox grant.
use super::{package_sha256,snapshot,PtcLanguage,DIR};
use crate::{study_project::StudyProject,study_workspace::WorkspaceLease};
use anyhow::{ensure,Result};
use litshop_plugins::{execution_result_guard::ResultGuard,ptc_program_wire::validate_manifest_dependencies,ptc_wire::decode_manifest};
use serde_json::{json,Value};
use sha2::{Digest,Sha256};
use std::{sync::Arc,time::{Duration,Instant}};
use uuid::Uuid;

const REVIEW_TTL:Duration=Duration::from_secs(120);
type Current=Arc<dyn Fn()->bool+Send+Sync+'static>;
#[derive(PartialEq,Eq)]
struct Evidence {project:Uuid,generation:u64,workspace:String,package:String}

/// Explicit owner review preview (not a wire payload or a tool definition).
/// Manifest is untrusted authored data verified by the current ResultGuard;
/// no source bytes, physical paths, provider identity or credentials here.
pub struct PtcCompilePreview {
    pub tool_id:String,pub language:PtcLanguage,pub authored_version:String,
    pub package_sha256:String,pub manifest_sha256:String,pub source_sha256:String,
    pub public_contract_sha256:Option<String>,pub manifest:Value,
    pub planned_log_relative:String,
}
impl PtcCompilePreview {
    /// No accepted installed compiler/runtime identity or guarded production
    /// worker is available for this purpose. This planned action cannot run.
    pub fn available(&self)->bool{false}
    fn check_disclosure(&self,guard:&ResultGuard)->Result<()> {
        let value=json!({"tool_id":self.tool_id,"language":match self.language{PtcLanguage::TypeScript=>"typescript",PtcLanguage::Python=>"python"},
            "authored_version":self.authored_version,"package_sha256":self.package_sha256,"manifest_sha256":self.manifest_sha256,
            "source_sha256":self.source_sha256,"public_contract_sha256":self.public_contract_sha256,"manifest":self.manifest,
            "planned_log_relative":self.planned_log_relative,"available":false});
        check_portable_display(&value)?;
        guard.check_json(&value)?;guard.check_bytes(&serde_json::to_vec(&value)?)
    }
}
/// Check decoded keys/strings of the bounded owner display, not source
/// text or serialized JSON escape syntax. Use the same recognizable locator
/// policy as portable research rules; do not rewrite authored contract bytes.
pub(super) fn check_portable_display(value:&Value)->Result<()> {
    let portable=|text:&str|!crate::prompt_framework::portable_text_has_local_path(text);
    let mut pending=vec![value];
    while let Some(v)=pending.pop(){match v{
        Value::String(s)=>ensure!(portable(s),"PTC compile preview requires portable relative locators"),
        Value::Array(a)=>pending.extend(a),
        Value::Object(o)=>{for(k,v)in o{ensure!(portable(k),"PTC compile preview requires portable relative locators");pending.push(v);}},
        _=>{},
    }}
    Ok(())
}
/// Outcome of acknowledging a current preview, not a compile success, approval
/// token, durable execution record or artifact. There was no compiler attempt.
pub struct PtcCompileNotAttempted {package_sha256:String}
impl PtcCompileNotAttempted {
    pub fn package_sha256(&self)->&str{&self.package_sha256}
    pub fn reason(&self)->&'static str{"PTC_MANAGED_TOOLCHAIN_UNVERIFIED"}
    pub fn attempted(&self)->bool{false}
}
/// Move-only, short-lived human-review lane. Uses the caller's existing
/// reviewed workspace lease and owner current-ness guard; never acquires
/// new permissions or a competing workspace lock. No model-supplied paths.
pub struct PtcCompilePreparation {
    project:StudyProject,ws:Arc<WorkspaceLease>,id:String,guard:ResultGuard,
    current:Current,expires:Instant,evidence:Evidence,
}
impl PtcCompilePreparation {
    pub fn prepare(project:&StudyProject,ws:Arc<WorkspaceLease>,id:&str,guard:&ResultGuard,current:Current)->Result<Self>{
        let expires=Instant::now()+REVIEW_TTL;
        let (evidence,_)=capture(project,&ws,id,guard,&||current()&&Instant::now()<expires)?;
        Ok(Self{project:project.clone(),ws,id:id.to_owned(),guard:guard.clone(),current,expires,evidence})
    }
    fn live(&self)->bool {Instant::now()<self.expires&&(self.current)()}
    /// Re-observe the whole package and its exact scope before disclosure. A
    /// changed manifest/source, generation, workspace, guard or stale owner
    /// review must not reuse the earlier preview.
    pub fn preview(&self)->Result<PtcCompilePreview>{
        let (evidence,preview)=capture(&self.project,&self.ws,&self.id,&self.guard,&||self.live())?;
        ensure!(evidence==self.evidence&&self.live(),"PTC compile review changed or expired");
        Ok(preview)
    }
    /// This acknowledgment consumes the review and truthfully reports no
    /// attempt. Future real compilation requires its own exact toolchain and
    /// worker review plus log-write guard; this receipt grants none of them.
    pub fn acknowledge_unavailable(self,approved:bool)->Result<PtcCompileNotAttempted>{
        ensure!(approved,"PTC compile review declined");
        let preview=self.preview()?;
        Ok(PtcCompileNotAttempted{package_sha256:preview.package_sha256})
    }
}
fn capture(project:&StudyProject,ws:&WorkspaceLease,id:&str,guard:&ResultGuard,live:&dyn Fn()->bool)->Result<(Evidence,PtcCompilePreview)>{
    ensure!(live(),"PTC compile review unavailable");
    project.revalidate()?;
    let current_project=project.snapshot()?;
    let project_id=Uuid::parse_str(&current_project.id)?;
    ws.verify_ptc_root_review(&project.review_workspace()?)?;
    let workspace=ws.ptc_workspace_stamp()?;
    let selected=snapshot(ws,id).map_err(|_|anyhow::anyhow!("Invalid PTC package"))?;
    // Check raw and decoded metadata. A JSON escaped string can contain a
    // known credential absent as a literal substring of raw manifest bytes.
    // Code is not displayed, but also reject credential-bearing source here;
    // executable artifacts should obtain secrets only through a future
    // separately approved host-managed mechanism, not pasted key values.
    let manifest=decode_manifest(&selected.metadata).map_err(|_|anyhow::anyhow!("Invalid PTC manifest"))?;
    guard.check_bytes(&selected.metadata)?;guard.check_json(&manifest)?;guard.check_bytes(&selected.src)?;
    let declared=selected.manifest.declared_contract().map_err(|_|anyhow::anyhow!("Invalid PTC public contract"))?;
    validate_manifest_dependencies(&selected.manifest.allowed_tools).map_err(|_|anyhow::anyhow!("Invalid PTC dependencies"))?;
    let package=package_sha256(project_id,&workspace,&selected);
    let preview=PtcCompilePreview{
        tool_id:id.to_owned(),language:selected.manifest.language,authored_version:selected.manifest.version.clone(),
        package_sha256:package.clone(),manifest_sha256:format!("{:x}",Sha256::digest(&selected.metadata)),
        source_sha256:format!("{:x}",Sha256::digest(&selected.src)),public_contract_sha256:declared.as_ref().map(|c|c.sha256().to_owned()),
        manifest,planned_log_relative:format!("{DIR}/{id}/log/compile.log"),
    };
    let latest=snapshot(ws,id).map_err(|_|anyhow::anyhow!("PTC package changed during review"))?;
    project.revalidate()?;let now=project.snapshot()?;
    ws.verify_ptc_root_review(&project.review_workspace()?)?;
    ensure!(latest.metadata==selected.metadata&&latest.src==selected.src&&now.id==current_project.id
        &&now.generation==current_project.generation&&ws.ptc_workspace_stamp()?==workspace&&live(),"PTC compile review changed");
    // The managed guard can change while resolving a source or scope. Check
    // the complete data to be disclosed again at the release boundary.
    guard.check_bytes(&latest.metadata)?;guard.check_bytes(&latest.src)?;preview.check_disclosure(guard)?;
    ensure!(live(),"PTC compile review unavailable");
    Ok((Evidence{project:project_id,generation:now.generation,workspace,package},preview))
}

#[cfg(all(test,target_os="linux"))]
mod tests {
    use super::*;
    use crate::study_workspace::{WorkspaceRights,WorkspaceRootReview};
    use std::{fs,sync::atomic::{AtomicBool,Ordering}};
    const TOOL:&str="ptc_preview";
    struct Fixture{_temp:tempfile::TempDir,project:StudyProject,lease:Arc<WorkspaceLease>,folder:std::path::PathBuf,library:std::path::PathBuf}
    impl Fixture {
        fn new()->Result<Self>{
            let temp=tempfile::tempdir_in(std::env::current_dir()?)?;let library=temp.path().join("library");litshop_core::Library::open(&library)?;
            let project=StudyProject::create(&temp.path().join("projects"),&library,"PTC preview","")?;
            let folder=project.workspace().join(DIR).join(TOOL);fs::create_dir_all(&folder)?;
            fs::write(folder.join("manifest.json"),br#"{"schema":2,"id":"ptc_preview","language":"python","version":"1.0","entry":"main.py","description":"Local formatter","input_schema":{"type":"object","properties":{},"required":[],"additionalProperties":false},"allowed_tools":[]}"#)?;
            fs::write(folder.join("main.py"),b"def run(input,ctx): return input\n")?;
            let lease=Arc::new(project.review_workspace()?.approve(true,WorkspaceRights::READ_ONLY)?);
            Ok(Self{_temp:temp,project,lease,folder,library})
        }
        fn review(&self,guard:&ResultGuard)->Result<PtcCompilePreparation>{PtcCompilePreparation::prepare(&self.project,self.lease.clone(),TOOL,guard,Arc::new(||true))}
    }
    #[test]fn reviewed_compile_preview_has_exact_package_and_not_attempted_receipt_without_writes()->Result<()> {
        let f=Fixture::new()?;let original=fs::read(f.folder.join("manifest.json"))?;
        let guard=ResultGuard::default();let review=f.review(&guard)?;let preview=review.preview()?;
        assert_eq!(preview.tool_id,TOOL);assert_eq!(preview.language,PtcLanguage::Python);
        assert_eq!(preview.manifest_sha256,format!("{:x}",Sha256::digest(&original)));
        assert!(preview.public_contract_sha256.is_some()&&!preview.available());
        assert_eq!(preview.planned_log_relative,".agents/tools/ptc_preview/log/compile.log");
        let receipt=review.acknowledge_unavailable(true)?;
        assert_eq!(receipt.package_sha256(),preview.package_sha256);assert!(!receipt.attempted());assert_eq!(receipt.reason(),"PTC_MANAGED_TOOLCHAIN_UNVERIFIED");
        assert!(!f.folder.join("log").exists());assert_eq!(fs::read(f.folder.join("manifest.json"))?,original);assert!(!f.lease.rights().write);
        assert!(f.review(&guard)?.acknowledge_unavailable(false).is_err());
        assert!(!f.folder.join("log").exists());Ok(())
    }
    #[test]fn compile_preview_refuses_same_uuid_foreign_root_stale_package_generation_and_owner()->Result<()> {
        let f=Fixture::new()?;let guard=ResultGuard::default();
        let other=StudyProject::create(&f._temp.path().join("projects"),&f.library,"Different root","")?;
        let foreign=Arc::new(WorkspaceRootReview::new(f.lease.project_id(),other.workspace(),&f.library)?.approve(true,WorkspaceRights::READ_ONLY)?);
        assert!(PtcCompilePreparation::prepare(&f.project,foreign,TOOL,&guard,Arc::new(||true)).is_err());
        let old=f.review(&guard)?;fs::write(f.folder.join("main.py"),b"def run(input,ctx): return {'changed': True}\n")?;
        assert!(old.acknowledge_unavailable(true).is_err());
        let old=f.review(&guard)?;let project=f.project.snapshot()?;f.project.update_metadata(project.generation,"Changed project","")?;
        assert!(old.preview().is_err());
        let live=Arc::new(AtomicBool::new(true));let l=live.clone();let review=PtcCompilePreparation::prepare(&f.project,f.lease.clone(),TOOL,&guard,Arc::new(move||l.load(Ordering::Acquire)))?;
        live.store(false,Ordering::Release);assert!(review.acknowledge_unavailable(true).is_err());
        let mut expired=f.review(&guard)?;expired.expires=Instant::now();assert!(expired.preview().is_err());
        assert!(!f.folder.join("log").exists());Ok(())
    }
    #[test]fn compile_preview_refuses_local_display_locators_but_preserves_portable_scientific_text()->Result<()> {
        let f=Fixture::new()?;let guard=ResultGuard::default();let file=f.folder.join("manifest.json");
        let mut manifest:Value=serde_json::from_slice(&fs::read(&file)?)?;
        for path in ["/home/owner/input.csv",r"C:\Users\owner\input.csv",r"\\server\share\input.csv","file:///private/input.csv"]{
            manifest["description"]=json!(format!("Read {path}"));
            fs::write(&file,serde_json::to_vec(&manifest)?)?;
            let err=f.review(&guard).err().expect("local display locator should be refused");
            assert!(err.to_string().contains("portable relative locators")&&!err.to_string().contains(path));
        }
        assert!(check_portable_display(&json!({"nested":{"/home/owner/file":"text"}})).is_err());
        assert!(check_portable_display(&json!({"nested":[r"C:\Users\owner\input.csv"]})).is_err());
        let portable=r"Read src/workspace/input.csv; derive x / y and \frac{a}{b} from https://example.org/users/paper";
        manifest["description"]=json!(portable);fs::write(&file,serde_json::to_vec(&manifest)?)?;
        // Source is never rendered; a benign local path within its code
        // should not become a public-description policy failure.
        fs::write(f.folder.join("main.py"),b"def run(input,ctx): return '/work/datasets/fixture.csv'\n")?;
        let preview=f.review(&guard)?.preview()?;
        assert_eq!(preview.manifest["description"],portable);
        assert!(!f.folder.join("log").exists());Ok(())
    }
    #[test]fn compile_preview_guard_checks_whole_raw_decoded_manifest_and_changed_policy()->Result<()> {
        let f=Fixture::new()?;let guard=ResultGuard::default();let review=f.review(&guard)?;
        guard.block();assert!(review.preview().is_err());
        let guard=ResultGuard::default();let sentinel=b"fixtureguardmarker";
        guard.replace_matcher(Arc::new(move|bytes|bytes.windows(sentinel.len()).any(|b|b==sentinel)));
        let file=f.folder.join("manifest.json");let original=fs::read_to_string(&file)?;
        // Known synthetic fixture string only after JSON Unicode decoding.
        fs::write(&file,original.replace("Local formatter",r"fixtureguard\u006darker"))?;
        assert!(f.review(&guard).err().is_some_and(|e|e.downcast_ref::<litshop_plugins::execution_result_guard::Withheld>().is_some()));
        // Manifest-wide checking, not just the public description/schema.
        fs::write(&file,original.replace("1.0","fixtureguardmarker"))?;
        assert!(f.review(&guard).err().is_some_and(|e|e.downcast_ref::<litshop_plugins::execution_result_guard::Withheld>().is_some()));
        fs::write(&file,original)?;fs::write(f.folder.join("main.py"),b"# fixtureguardmarker\ndef run(input,ctx): return input\n")?;
        assert!(f.review(&guard).err().is_some_and(|e|e.downcast_ref::<litshop_plugins::execution_result_guard::Withheld>().is_some()));
        assert!(!f.folder.join("log").exists());Ok(())
    }
}
