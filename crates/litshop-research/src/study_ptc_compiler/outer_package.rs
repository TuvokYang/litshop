//! Existing-only owner-side observation of the intended outer research-ID
//! PTC package + independent workspace/tmp proof. Not a registered loader,
//! migration, compiler launch, log write, artifact, or grant.
use super::{digest,snapshot_from_members,owner_compile_preview::check_portable_display,PtcLanguage,DIR};
use crate::{study_project::StudyProject,study_workspace::{OuterPtcPackageRead,WorkspaceLease,RelativePath}};
use anyhow::{ensure,Result};
use litshop_plugins::{execution_result_guard::ResultGuard,ptc_program_wire::validate_manifest_dependencies,ptc_wire::decode_manifest};
use sha2::{Digest,Sha256};
use serde_json::json;
use uuid::Uuid;

/// Inert observation metadata only. Relative names below are anchored to
/// the outer research root, except the explicit inner scratch label. No
/// source bytes, absolute paths, raw identity handles or execution grant.
pub struct OuterPtcPackageObservation {
    pub tool_id:String,pub language:PtcLanguage,pub project_generation:u64,
    pub package_sha256:String,pub source_sha256:String,pub manifest_sha256:String,
    pub scope_observation_sha256:String,pub public_contract_sha256:Option<String>,
    pub manifest_relative:String,pub source_relative:String,pub planned_log_relative:String,
}
impl OuterPtcPackageObservation {
    pub fn metadata_root(&self)->&'static str{"research/.agents/tools"}
    pub fn scratch_root(&self)->&'static str{"workspace/tmp"}
    pub fn available(&self)->bool{false}
}
fn no_legacy_collision(ws:&WorkspaceLease,id:&str)->Result<()> {
    // Inspect only bounded names/types in the legacy inner tools directory.
    // Never read or prefer inner source. An unsafe/truncated listing cannot
    // prove absence of a competing name. Same-name legacy recipe/package
    // requires an explicit migration/selection decision before outer use.
    let relative=RelativePath::new(DIR)?;
    let listing=match ws.list(Some(&relative),crate::study_ptc::MAX_TOOL_DIRECTORY_ENTRIES){
        Ok(value)=>value,
        Err(e) if e.chain().any(|c|c.downcast_ref::<std::io::Error>().is_some_and(|e|e.kind()==std::io::ErrorKind::NotFound))=>return Ok(()),
        Err(_)=>anyhow::bail!("Cannot establish absence of legacy PTC collision"),
    };
    ensure!(!listing.truncated&&listing.skipped_unsafe==0,"Cannot establish absence of legacy PTC collision");
    let path=format!("{DIR}/{id}");let recipe=format!("{path}.json");
    ensure!(!listing.entries.iter().any(|e|e.path.eq_ignore_ascii_case(&path)||e.path.eq_ignore_ascii_case(&recipe)),"Outer PTC conflicts with a legacy workspace package or recipe");
    Ok(())
}
/// Host selects the exact StudyProject and already-held inner workspace.
/// Missing outer root/member or missing/unsafe workspace/tmp fails closed;
/// there is no implicit directory creation or fallback to current inner
/// packages, OS temp, siblings, provider paths, or arbitrary files.
/// Unlike the existing legacy compile API, this route cannot launch anything.
pub fn observe_outer_ptc_package(project:&StudyProject,workspace:&WorkspaceLease,id:&str,guard:&ResultGuard,current:&dyn Fn()->bool)->Result<OuterPtcPackageObservation>{
    ensure!(current(),"Outer PTC observation unavailable");
    project.revalidate()?;let scope=project.snapshot()?;let project_id=Uuid::parse_str(&scope.id)?;
    workspace.verify_ptc_root_review(&project.review_workspace()?)?;
    let inner=workspace.ptc_workspace_stamp()?;
    let temporary=workspace.temporary_directory_proof()?;
    let scratch=workspace.ptc_temporary_stamp(&temporary)?;
    // Validate name before inspecting any legacy path, and open the outer
    // source through the fixed, private handle-relative reader, not a generic
    // WorkspaceRootReview pointing at the research control directory.
    let outer=OuterPtcPackageRead::open(project,id).map_err(|_|anyhow::anyhow!("Outer PTC package unavailable"))?;
    no_legacy_collision(workspace,id)?;
    let outer_stamp=outer.scope_stamp()?;
    let selected=snapshot_from_members(id,|leaf,max|outer.read_member(leaf,max)).map_err(|_|anyhow::anyhow!("Invalid outer PTC package"))?;
    let manifest=decode_manifest(&selected.metadata).map_err(|_|anyhow::anyhow!("Invalid outer PTC manifest"))?;
    guard.check_bytes(&selected.metadata)?;guard.check_json(&manifest)?;guard.check_bytes(&selected.src)?;check_portable_display(&manifest)?;
    validate_manifest_dependencies(&selected.manifest.allowed_tools).map_err(|_|anyhow::anyhow!("Invalid outer PTC dependencies"))?;
    let contract=selected.manifest.declared_contract().map_err(|_|anyhow::anyhow!("Invalid outer PTC public contract"))?;
    let manifest_relative=format!("{DIR}/{id}/manifest.json");let source_relative=format!("{DIR}/{id}/{}",selected.manifest.entry);
    let package=digest(&[b"litshop-outer-ptc-package-v1",project_id.as_bytes(),outer_stamp.as_bytes(),manifest_relative.as_bytes(),
        &selected.metadata,source_relative.as_bytes(),&selected.src]);
    let scope_observation_sha256=digest(&[b"litshop-outer-ptc-observation-v1",project_id.as_bytes(),&scope.generation.to_be_bytes(),
        package.as_bytes(),inner.as_bytes(),scratch.as_bytes()]);
    let observation=OuterPtcPackageObservation{
        tool_id:id.to_owned(),language:selected.manifest.language,project_generation:scope.generation,package_sha256:package,
        source_sha256:format!("{:x}",Sha256::digest(&selected.src)),manifest_sha256:format!("{:x}",Sha256::digest(&selected.metadata)),scope_observation_sha256,
        public_contract_sha256:contract.as_ref().map(|d|d.sha256().to_owned()),manifest_relative,source_relative,
        planned_log_relative:format!("{DIR}/{id}/log/compile.log"),
    };
    let latest=snapshot_from_members(id,|leaf,max|outer.read_member(leaf,max)).map_err(|_|anyhow::anyhow!("Outer PTC package changed"))?;
    outer.revalidate()?;project.revalidate()?;let now=project.snapshot()?;
    workspace.verify_ptc_root_review(&project.review_workspace()?)?;workspace.revalidate_temporary_directory(&temporary)?;
    no_legacy_collision(workspace,id)?;
    ensure!(now.id==scope.id&&now.generation==scope.generation&&latest.metadata==selected.metadata&&latest.src==selected.src
        &&outer.scope_stamp()?==outer_stamp&&workspace.ptc_workspace_stamp()?==inner&&workspace.ptc_temporary_stamp(&temporary)?==scratch&&current(),"Outer PTC observation changed");
    guard.check_bytes(&latest.metadata)?;guard.check_json(&manifest)?;guard.check_bytes(&latest.src)?;
    // All disclosed strings (hashes and portable names, not body) are checked
    // in addition to the complete manifest and selected source above.
    let display=json!({"tool_id":observation.tool_id,"manifest":observation.manifest_relative,"source":observation.source_relative,
        "log":observation.planned_log_relative,"package_sha256":observation.package_sha256,"source_sha256":observation.source_sha256,
        "manifest_sha256":observation.manifest_sha256,"scope_sha256":observation.scope_observation_sha256,"contract_sha256":observation.public_contract_sha256});
    check_portable_display(&display)?;guard.check_json(&display)?;guard.check_bytes(&serde_json::to_vec(&display)?)?;
    ensure!(current(),"Outer PTC observation unavailable");Ok(observation)
}

#[cfg(all(test,target_os="linux"))]
mod tests{
    use super::*;
    use crate::study_workspace::{WorkspaceRights,WorkspaceRootReview};
    use std::{fs,path::{Path,PathBuf},os::unix::fs::{DirBuilderExt,symlink}};
    const ID:&str="ptc_demo";
    const SRC:&[u8]=b"def run(input,ctx): return {'outer': True}\n";
    fn private(path:&Path)->Result<()>{fs::DirBuilder::new().recursive(true).mode(0o700).create(path)?;Ok(())}
    fn package(root:&Path,source:&[u8])->Result<PathBuf>{
        let dir=root.join(DIR).join(ID);private(&dir)?;
        fs::write(dir.join("manifest.json"),br#"{"schema":2,"id":"ptc_demo","version":"1.0","language":"python","entry":"main.py","allowed_tools":[],"description":"Local result","input_schema":{"type":"object","properties":{},"required":[],"additionalProperties":false}}"#)?;
        fs::write(dir.join("main.py"),source)?;Ok(dir)
    }
    struct Fixture{_root:tempfile::TempDir,library:PathBuf,project:StudyProject}
    impl Fixture{
        fn new()->Result<Self>{
            let root=tempfile::tempdir_in(std::env::current_dir()?)?;let library=root.path().join("library");litshop_core::Library::open(&library)?;
            let project=StudyProject::create(&root.path().join("projects"),&library,"Dual root","")?;
            Ok(Self{_root:root,library,project})
        }
        fn observe(&self,ws:&WorkspaceLease)->Result<OuterPtcPackageObservation>{observe_outer_ptc_package(&self.project,ws,ID,&ResultGuard::default(),&||true)}
    }
    #[test]fn outer_ptc_observation_has_exact_dual_roots_and_no_inner_shadow()->Result<()> {
        let f=Fixture::new()?;let outer=package(f.project.root(),SRC)?;
        let ws=f.project.review_workspace()?.approve(true,WorkspaceRights::READ_ONLY)?;
        let first=f.observe(&ws)?;assert_eq!(first.source_sha256,format!("{:x}",Sha256::digest(SRC)));
        assert_eq!(first.metadata_root(),"research/.agents/tools");assert_eq!(first.scratch_root(),"workspace/tmp");
        assert_eq!(first.planned_log_relative,".agents/tools/ptc_demo/log/compile.log");assert!(!first.available());
        assert!(!outer.join("log").exists()&&!f.project.root().join(".litshop-workspace").exists());
        let legacy=package(f.project.workspace(),b"def run(input,ctx): return {'inner': True}\n")?;
        assert!(f.observe(&ws).err().is_some_and(|e|e.to_string().contains("conflicts")));
        // An explicit owner migration is future work; this fixture moves
        // its own synthetic legacy directory aside only to test missing outer.
        fs::rename(&outer,outer.with_file_name("ptc_outer_saved"))?;
        assert!(f.observe(&ws).is_err());assert!(!legacy.join("log").exists());Ok(())
    }
    #[test]fn outer_ptc_rejects_absent_scratch_and_foreign_workspace_without_creating_paths()->Result<()> {
        let f=Fixture::new()?;let outer=package(f.project.root(),SRC)?;
        fs::remove_dir(f.project.workspace().join("tmp"))?;
        let ws=f.project.review_workspace()?.approve(true,WorkspaceRights{list:true,read:true,write:true,delete:false})?;
        assert!(f.observe(&ws).is_err());assert!(!f.project.workspace().join("tmp").exists());assert!(!outer.join("log").exists());
        ws.prepare_temporary_directory(true,&||true)?;
        assert!(f.observe(&ws).is_ok());
        let elsewhere=StudyProject::create(&f._root.path().join("projects"),&f.library,"Other root","")?;
        let foreign=WorkspaceRootReview::new(ws.project_id(),elsewhere.workspace(),&f.library)?.approve(true,WorkspaceRights::READ_ONLY)?;
        assert!(f.observe(&foreign).is_err());assert!(!outer.join("log").exists());Ok(())
    }
    #[test]fn outer_ptc_uses_explicit_external_execution_workspace_tmp()->Result<()> {
        let root=tempfile::tempdir_in(std::env::current_dir()?)?;
        let library=root.path().join("library");litshop_core::Library::open(&library)?;
        let external=root.path().join("selected-workspace");private(&external)?;
        let project=StudyProject::create_with_workspace(&root.path().join("projects"),&library,"Selected workspace","",Some(&external))?;
        assert_eq!(project.workspace(),external.as_path());let outer=package(project.root(),SRC)?;
        let ws=project.review_workspace()?.approve(true,WorkspaceRights{list:true,read:true,write:true,delete:false})?;
        let observe=||observe_outer_ptc_package(&project,&ws,ID,&ResultGuard::default(),&||true);
        assert!(observe().is_err());assert!(!external.join("tmp").exists());
        ws.prepare_temporary_directory(true,&||true)?;
        assert!(observe().is_ok()&&external.join("tmp").is_dir());
        assert!(!project.root().join("tmp").exists()&&!outer.join("log").exists());Ok(())
    }
    #[test]fn outer_ptc_source_and_metadata_directory_links_never_follow_siblings()->Result<()> {
        let f=Fixture::new()?;let outer=package(f.project.root(),SRC)?;
        let ws=f.project.review_workspace()?.approve(true,WorkspaceRights::READ_ONLY)?;
        let reader=OuterPtcPackageRead::open(&f.project,ID)?;
        assert!(reader.read_member("../../schedule.sqlite3",64).is_err());
        fs::rename(outer.join("main.py"),outer.join("retained.py"))?;
        symlink("retained.py",outer.join("main.py"))?;assert!(f.observe(&ws).is_err());
        let tools=outer.parent().unwrap();fs::rename(tools,tools.with_file_name("saved-tools"))?;
        symlink("saved-tools",tools)?;assert!(reader.revalidate().is_err()&&f.observe(&ws).is_err());
        assert!(!tools.join(ID).join("log").exists());Ok(())
    }
}
