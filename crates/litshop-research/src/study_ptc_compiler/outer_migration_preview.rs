//! Read-only migration plan, not an owner write review or a durable copy
//! receipt. The selected source remains in the legacy inner workspace.
use super::{directory,snapshot,snapshot_from_members,package_sha256,digest,Snapshot,DIR,owner_compile_preview::check_portable_display};
use crate::{study_project::StudyProject,study_workspace::{WorkspaceLease,OuterPtcPackageRead,OuterPtcDestinationPresence,probe_outer_ptc_destination}};
use anyhow::{ensure,Result};
use litshop_plugins::{execution_result_guard::ResultGuard,ptc_program_wire::validate_manifest_dependencies,ptc_wire::{decode_manifest,is_name}};
use serde_json::json;
use sha2::{Digest,Sha256};
use uuid::Uuid;

#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub enum PtcMigrationDestination {VacantAtObservation,ExistingIdenticalNoOp,BlockedCollisionNoOp}
/// Host-side relative plan. No compiler, copy, delete, initialization,
/// loader registration or authority follows from any disposition.
pub struct PtcMigrationPreview {
    pub tool_id:String,pub project_generation:u64,pub source_manifest_sha256:String,pub source_entry_sha256:String,
    pub existing_destination_manifest_sha256:Option<String>,pub existing_destination_entry_sha256:Option<String>,
    pub source_manifest_relative:String,pub source_entry_relative:String,
    pub destination_manifest_relative:String,pub destination_entry_relative:String,
    pub legacy_additional_entries:usize,pub destination:PtcMigrationDestination,pub observation_sha256:String,
}
impl PtcMigrationPreview {
    pub fn source_root(&self)->&'static str{"workspace"}
    pub fn destination_root(&self)->&'static str{"research"}
    pub fn applied(&self)->bool{false}
}
pub(super) fn sha(bytes:&[u8])->String{format!("{:x}",Sha256::digest(bytes))}
pub(super) fn guard_source(snap:&Snapshot,guard:&ResultGuard)->Result<()> {
    let manifest=decode_manifest(&snap.metadata).map_err(|_|anyhow::anyhow!("Invalid PTC migration manifest"))?;
    guard.check_bytes(&snap.metadata)?;guard.check_json(&manifest)?;guard.check_bytes(&snap.src)?;check_portable_display(&manifest)?;
    snap.manifest.declared_contract().map_err(|_|anyhow::anyhow!("Invalid PTC migration contract"))?;
    validate_manifest_dependencies(&snap.manifest.allowed_tools).map_err(|_|anyhow::anyhow!("Invalid PTC migration dependencies"))?;
    Ok(())
}
pub(super) fn legacy_snapshot(ws:&WorkspaceLease,id:&str)->Result<(Snapshot,usize)> {
    let selected_path=format!("{DIR}/{id}");let recipe_path=format!("{selected_path}.json");
    // No legacy same-name JSON recipe or case-only alternate is accepted
    // as a source. Existing declarative tools remain in their original lane.
    let names=directory(ws,DIR)?;
    ensure!(!names.iter().any(|e|e.path.eq_ignore_ascii_case(&recipe_path)||e.path.eq_ignore_ascii_case(&selected_path)&&e.path!=selected_path),"Legacy PTC name collision");
    let snap=snapshot(ws,id)?;
    // Count every non-member, even hidden reserved and invalid names.
    // No extra contents are read or exposed.
    let extra=ws.ptc_package_extra_member_count(id,&snap.manifest.entry)?;
    Ok((snap,extra))
}
/// Prepare a bounded, current read-only plan to copy the selected manifest and
/// entry bytes to the new canonical outer research directory. Root must
/// already exist privately and safely; no auto initialization. Even an exact
/// existing destination is a no-op, never permission to overwrite or retire
/// the legacy package. The real copy and durable verify/commit are future work.
pub fn preview_legacy_ptc_migration(project:&StudyProject,workspace:&WorkspaceLease,id:&str,guard:&ResultGuard,current:&dyn Fn()->bool)->Result<PtcMigrationPreview>{
    ensure!(current()&&is_name(id),"PTC migration review unavailable");
    project.revalidate()?;let scope=project.snapshot()?;let project_id=Uuid::parse_str(&scope.id)?;
    workspace.verify_ptc_root_review(&project.review_workspace()?)?;let workspace_stamp=workspace.ptc_workspace_stamp()?;
    let (source,extra)=legacy_snapshot(workspace,id).map_err(|_|anyhow::anyhow!("Legacy PTC migration source unavailable or colliding"))?;
    guard_source(&source,guard)?;
    let source_package=package_sha256(project_id,&workspace_stamp,&source);
    let destination=probe_outer_ptc_destination(project,id).map_err(|_|anyhow::anyhow!("Outer PTC destination must be safely prepared and reviewed first"))?;
    // Exact existing candidate only: malformed, symlink, unsafe or other
    // conflict is still blocked. Never follow alternate name or read sibling.
    let existing=if destination.presence==OuterPtcDestinationPresence::ExactPackageName {
        match OuterPtcPackageRead::open(project,id){
            Ok(reader)=>match snapshot_from_members(id,|leaf,max|reader.read_member(leaf,max)){
                Ok(snap)=>{guard_source(&snap,guard)?;let stamp=reader.scope_stamp()?;Some((reader,snap,stamp))},
                Err(_)=>None,
            },
            Err(_)=>None,
        }
    }else{None};
    let disposition=match destination.presence{
        OuterPtcDestinationPresence::Vacant=>PtcMigrationDestination::VacantAtObservation,
        OuterPtcDestinationPresence::ExactPackageName if existing.as_ref().is_some_and(|(_,s,_)|s.metadata==source.metadata&&s.src==source.src)=>PtcMigrationDestination::ExistingIdenticalNoOp,
        _=>PtcMigrationDestination::BlockedCollisionNoOp,
    };
    let (existing_manifest,existing_entry,existing_stamp)=existing.as_ref().map(|(_,s,stamp)|(Some(sha(&s.metadata)),Some(sha(&s.src)),stamp.as_str())).unwrap_or((None,None,""));
    let source_manifest_relative=format!("{DIR}/{id}/manifest.json");let source_entry_relative=format!("{DIR}/{id}/{}",source.manifest.entry);
    let disposition_tag:&[u8]=match disposition{PtcMigrationDestination::VacantAtObservation=>b"vacant",PtcMigrationDestination::ExistingIdenticalNoOp=>b"identical",PtcMigrationDestination::BlockedCollisionNoOp=>b"collision"};
    let observation_sha256=digest(&[b"litshop-ptc-migration-preview-v1",project_id.as_bytes(),&scope.generation.to_be_bytes(),source_package.as_bytes(),
        destination.stamp.as_bytes(),disposition_tag,
        existing_stamp.as_bytes(),existing_manifest.as_deref().unwrap_or("").as_bytes(),existing_entry.as_deref().unwrap_or("").as_bytes(),&(extra as u64).to_be_bytes()]);
    let result=PtcMigrationPreview{tool_id:id.to_owned(),project_generation:scope.generation,source_manifest_sha256:sha(&source.metadata),source_entry_sha256:sha(&source.src),
        existing_destination_manifest_sha256:existing_manifest,existing_destination_entry_sha256:existing_entry,
        destination_manifest_relative:source_manifest_relative.clone(),destination_entry_relative:source_entry_relative.clone(),source_manifest_relative,source_entry_relative,
        legacy_additional_entries:extra,destination:disposition,observation_sha256};
    // Re-read both valid byte snapshots and root/collision observations.
    // This proves the bounded observation only, not a held future copy reservation.
    let (latest,latest_extra)=legacy_snapshot(workspace,id)?;
    ensure!(latest.metadata==source.metadata&&latest.src==source.src&&latest_extra==extra,"Legacy PTC source changed during review");
    guard_source(&latest,guard)?;
    if let Some((reader,snap,stamp))=&existing{
        let latest=snapshot_from_members(id,|leaf,max|reader.read_member(leaf,max))?;
        ensure!(latest.metadata==snap.metadata&&latest.src==snap.src&&reader.scope_stamp()?==*stamp,"Outer PTC existing destination changed");
        guard_source(&latest,guard)?;
    }
    project.revalidate()?;let now=project.snapshot()?;
    workspace.verify_ptc_root_review(&project.review_workspace()?)?;
    ensure!(now.id==scope.id&&now.generation==scope.generation&&workspace.ptc_workspace_stamp()?==workspace_stamp
        &&probe_outer_ptc_destination(project,id)?==destination&&current(),"PTC migration review changed");
    let display=json!({"tool":result.tool_id,"source_manifest":result.source_manifest_relative,"source_entry":result.source_entry_relative,
        "source_manifest_sha256":result.source_manifest_sha256,"source_entry_sha256":result.source_entry_sha256,
        "destination_manifest":result.destination_manifest_relative,"destination_entry":result.destination_entry_relative,
        "existing_destination_manifest_sha256":result.existing_destination_manifest_sha256,"existing_destination_entry_sha256":result.existing_destination_entry_sha256,
        "observation_sha256":result.observation_sha256});
    check_portable_display(&display)?;guard.check_json(&display)?;guard.check_bytes(&serde_json::to_vec(&display)?)?;
    ensure!(current(),"PTC migration review unavailable");Ok(result)
}

#[cfg(all(test,target_os="linux"))]
mod tests{
    use super::*;
    use crate::study_workspace::WorkspaceRights;
    use std::{fs,path::{Path,PathBuf},os::unix::fs::{DirBuilderExt,symlink}};
    const ID:&str="ptc_migrate";
    const MANIFEST:&[u8]=br#"{"schema":2,"id":"ptc_migrate","version":"1.0","language":"python","entry":"main.py","allowed_tools":[],"description":"Local formatter","input_schema":{"type":"object","properties":{},"required":[],"additionalProperties":false}}"#;
    const SOURCE:&[u8]=b"def run(input,ctx): return input\n";
    fn private(path:&Path)->Result<()>{fs::DirBuilder::new().recursive(true).mode(0o700).create(path)?;Ok(())}
    fn package(path:&Path,source:&[u8])->Result<()>{private(path)?;fs::write(path.join("manifest.json"),MANIFEST)?;fs::write(path.join("main.py"),source)?;Ok(())}
    struct Fixture{_root:tempfile::TempDir,project:StudyProject,ws:WorkspaceLease,source:PathBuf,destination:PathBuf,tools:PathBuf}
    impl Fixture{
        fn new()->Result<Self>{
            let root=tempfile::tempdir_in(std::env::current_dir()?)?;let library=root.path().join("library");litshop_core::Library::open(&library)?;
            let project=StudyProject::create(&root.path().join("projects"),&library,"Migration preview","")?;
            let source=project.workspace().join(DIR).join(ID);package(&source,SOURCE)?;
            let tools=project.root().join(DIR);private(&tools)?;let destination=tools.join(ID);
            let ws=project.review_workspace()?.approve(true,WorkspaceRights::READ_ONLY)?;
            Ok(Self{_root:root,project,ws,source,destination,tools})
        }
        fn preview(&self)->Result<PtcMigrationPreview>{preview_legacy_ptc_migration(&self.project,&self.ws,ID,&ResultGuard::default(),&||true)}
    }
    #[test]fn legacy_ptc_migration_exact_source_hashes_and_vacancy_preserve_all_data()->Result<()> {
        let f=Fixture::new()?;fs::write(f.source.join("extra.txt"),"Keep legacy data")?;
        fs::write(f.tools.join("sibling.txt"),"Keep outer sibling")?;fs::write(f.project.workspace().join("tmp/canary"),"Keep scratch")?;
        let preview=f.preview()?;assert_eq!(preview.destination,PtcMigrationDestination::VacantAtObservation);
        assert_eq!(preview.source_manifest_sha256,sha(MANIFEST));assert_eq!(preview.source_entry_sha256,sha(SOURCE));assert_eq!(preview.legacy_additional_entries,1);
        assert!(preview.existing_destination_manifest_sha256.is_none()&&preview.existing_destination_entry_sha256.is_none()&&!preview.applied());
        assert!(!f.destination.exists()&&!f.source.join("log").exists());
        assert_eq!(fs::read(f.source.join("main.py"))?,SOURCE);assert_eq!(fs::read(f.source.join("manifest.json"))?,MANIFEST);
        assert_eq!(fs::read(f.source.join("extra.txt"))?,b"Keep legacy data");assert_eq!(fs::read(f.tools.join("sibling.txt"))?,b"Keep outer sibling");assert_eq!(fs::read(f.project.workspace().join("tmp/canary"))?,b"Keep scratch");Ok(())
    }
    #[test]fn legacy_ptc_migration_counts_reserved_members_without_reading_them()->Result<()>{
        let f=Fixture::new()?;private(&f.source.join(".litshop-workspace"))?;
        fs::write(f.source.join(".LITSHOP-WORKSPACE"),b"synthetic retained data")?;
        let p=f.preview()?;assert_eq!(p.legacy_additional_entries,2);
        assert!(!p.applied()&&!f.destination.exists());Ok(())
    }
    #[test]fn legacy_ptc_migration_existing_identical_and_different_are_noops()->Result<()> {
        let f=Fixture::new()?;package(&f.destination,SOURCE)?;
        let first=f.preview()?;assert_eq!(first.destination,PtcMigrationDestination::ExistingIdenticalNoOp);
        assert_eq!(first.existing_destination_manifest_sha256.as_deref(),Some(first.source_manifest_sha256.as_str()));assert!(!first.applied());
        let other=b"def run(input,ctx): return 123\n";fs::write(f.destination.join("main.py"),other)?;
        let second=f.preview()?;assert_eq!(second.destination,PtcMigrationDestination::BlockedCollisionNoOp);
        assert_eq!(second.existing_destination_entry_sha256,Some(sha(other)));assert!(!second.applied());
        assert_eq!(fs::read(f.destination.join("main.py"))?,other);assert_eq!(fs::read(f.source.join("main.py"))?,SOURCE);Ok(())
    }
    #[test]fn legacy_ptc_migration_missing_outer_parent_and_legacy_recipe_refuse_without_init()->Result<()> {
        let f=Fixture::new()?;let saved=f.tools.with_file_name("retained-tools");fs::rename(&f.tools,&saved)?;
        assert!(f.preview().is_err());assert!(!f.tools.exists());fs::rename(saved,&f.tools)?;
        let recipe=f.source.with_file_name("ptc_migrate.json");fs::write(&recipe,b"Retain legacy declaration")?;
        assert!(f.preview().is_err());assert!(!f.destination.exists());
        assert_eq!(fs::read(recipe)?,b"Retain legacy declaration");assert_eq!(fs::read(f.source.join("main.py"))?,SOURCE);Ok(())
    }
    #[test]fn legacy_ptc_migration_unresolved_private_namespace_blocks_vacant_and_identical()->Result<()>{
        let f=Fixture::new()?;
        // A selected or different package's private intent/stage blocks
        // even an otherwise vacant/identical target. Case variants cannot
        // turn uncertain prior publication into a fresh copy suggestion.
        for name in [".litshop-ptc-copy-ptc_migrate",".LITSHOP-PTC-COPY-ptc_other",
            ".litshop-ptc-stage-00000000-0000-4000-8000-000000000001",".LITSHOP-PTC-STAGE-unknown"]{
            let reserved=f.tools.join(name);private(&reserved)?;
            fs::write(reserved.join("canary"),b"retained private state")?;
            let p=f.preview()?;assert_eq!(p.destination,PtcMigrationDestination::BlockedCollisionNoOp);
            assert!(p.existing_destination_manifest_sha256.is_none()&&!p.applied());
            assert!(!f.destination.exists());
            package(&f.destination,SOURCE)?;
            let p=f.preview()?;assert_eq!(p.destination,PtcMigrationDestination::BlockedCollisionNoOp);
            assert!(p.existing_destination_entry_sha256.is_none()&&!p.applied());
            assert_eq!(fs::read(f.destination.join("main.py"))?,SOURCE);
            assert_eq!(fs::read(reserved.join("canary"))?,b"retained private state");
            // Move synthetic entries aside, never an operation of preview.
            fs::rename(&reserved,f.tools.join(format!("retained-{}",Uuid::new_v4())))?;
            fs::rename(&f.destination,f.tools.join(format!("retained-{}",Uuid::new_v4())))?;
            assert_eq!(f.preview()?.destination,PtcMigrationDestination::VacantAtObservation);
        }
        assert_eq!(fs::read(f.source.join("manifest.json"))?,MANIFEST);
        assert_eq!(fs::read(f.source.join("main.py"))?,SOURCE);Ok(())
    }
    #[test]fn legacy_ptc_migration_case_recipe_and_link_collisions_never_follow_or_overwrite()->Result<()> {
        let f=Fixture::new()?;let case=f.tools.join("PTC_MIGRATE");private(&case)?;
        let p=f.preview()?;assert_eq!(p.destination,PtcMigrationDestination::BlockedCollisionNoOp);assert!(p.existing_destination_entry_sha256.is_none());fs::rename(&case,f.tools.join("saved_case"))?;
        let recipe=f.tools.join("ptc_migrate.json");fs::write(&recipe,b"Synthetic unrelated recipe")?;
        assert_eq!(f.preview()?.destination,PtcMigrationDestination::BlockedCollisionNoOp);fs::rename(&recipe,f.tools.join("saved_recipe.json"))?;
        symlink(&f.source,&f.destination)?;
        let p=f.preview()?;assert_eq!(p.destination,PtcMigrationDestination::BlockedCollisionNoOp);assert!(!p.applied()&&p.existing_destination_manifest_sha256.is_none());
        assert!(fs::symlink_metadata(&f.destination)?.file_type().is_symlink());assert_eq!(fs::read(f.source.join("main.py"))?,SOURCE);Ok(())
    }
}
