//! Mandatory **pre-mutation** checkpoint for typed Agent workspace edits.
//! A reviewed mutation is one risk batch; read-only calls never checkpoint.
//! No model arguments select a backup store, backend, project or restore action.
//! Temporary scratch under exactly workspace/tmp remains excluded by design
//! and still uses the existing before-image mutation journal.
use crate::study_workspace::{MutationKind,MutationReceipt,RelativePath,WorkspaceLease,WorkspaceRights};
use crate::workspace_snapshots::{NativeSnapshotBackend,SnapshotBackend,SnapshotContentPolicy,SnapshotEntryKind,SnapshotOrigin,SnapshotStore,SnapshotToolCategory};
use litshop_plugins::execution_result_guard::{ResultGuard,SnapshotContentGuard};
use anyhow::{ensure,Context,Result};
use std::{path::{Path,PathBuf},sync::Arc};
use uuid::Uuid;
pub use litshop_plugins::acp::WorkspaceCheckpointBlocked;
impl SnapshotContentPolicy for SnapshotContentGuard{
    fn check_current(&self)->Result<()>{SnapshotContentGuard::check_current(self)}
    fn check_chunk(&self,bytes:&[u8])->Result<()>{SnapshotContentGuard::check_chunk(self,bytes)}
    fn overlap_bytes(&self)->usize{SnapshotContentGuard::overlap_bytes(self)}
    fn has_known_matcher(&self)->bool{SnapshotContentGuard::has_known_matcher(self)}
}


/// Backing lease only: read/list capabilities needed to verify the exact
/// before-image. Public tool descriptors, owner selection and model dispatch
/// remain confined to their original reviewed rights. No new read tool.
pub(crate) fn grant_capture_rights(mut rights:WorkspaceRights)->WorkspaceRights{
    if rights.write||rights.delete{
        rights.read=true;
        rights.list=true;
    }
    rights
}

/// Device-local store location. This is owner-host configuration, not a
/// workspace filename or an Agent-visible tool parameter.
#[derive(Clone,Copy)]
enum OwnerKind{Research,IndependentChat}
fn owner_snapshot_store_path(kind:OwnerKind,scope_id:Uuid)->Result<PathBuf>{
    ensure!(!scope_id.is_nil(),"Invalid snapshot owner identity");
    let namespace=match kind{OwnerKind::Research=>"research",OwnerKind::IndependentChat=>"chat"};
    Ok(litshop_plugins::agent_profiles::default_registry_path()?
        .parent().context("Snapshot storage unavailable")?
        .join("workspace-snapshots").join(namespace).join(scope_id.to_string()))
}
/// A study UUID and chat UUID are not interchangeable, even if an imported
/// research archive deliberately happens to use the same value.
pub fn default_snapshot_store_path(scope_id:Uuid)->Result<PathBuf>{
    owner_snapshot_store_path(OwnerKind::Research,scope_id)
}
pub fn default_chat_snapshot_store_path(chat_id:Uuid)->Result<PathBuf>{
    owner_snapshot_store_path(OwnerKind::IndependentChat,chat_id)
}

// The native store deliberately requires an existing parent and validates
// every ancestor. Create only the absent fixed device store ancestors,
// one level at a time after the lease's independent nonoverlap check.
fn ensure_snapshot_parent(path:&Path,lease:&WorkspaceLease,depth:usize)->Result<()>{
    ensure!(depth<16&&path.is_absolute(),"Snapshot parent unavailable");
    match std::fs::symlink_metadata(path){
        Ok(m)=>{
            ensure!(m.is_dir()&&!m.file_type().is_symlink(),"Invalid snapshot parent");
            #[cfg(windows)]{use std::os::windows::fs::MetadataExt;ensure!(m.file_attributes()&0x400==0,"Invalid snapshot parent");}
            return Ok(())
        },
        Err(e) if e.kind()==std::io::ErrorKind::NotFound=>{},
        Err(e)=>return Err(e.into()),
    }
    ensure_snapshot_parent(path.parent().context("Missing snapshot ancestor")?,lease,depth+1)?;
    lease.check_snapshot_storage(path)?;
    #[cfg(unix)]{
        use std::os::unix::fs::DirBuilderExt;
        match std::fs::DirBuilder::new().mode(0o700).create(path){
            Ok(())=>{},
            Err(e) if e.kind()==std::io::ErrorKind::AlreadyExists=>{},
            Err(e)=>return Err(e.into()),
        }
    }
    #[cfg(windows)]{
        let p=crate::study_workspace::SecretHostDirectory::open(path.parent().context("Missing snapshot parent")?)?;
        if !path.exists(){p.create_child(path.file_name().and_then(|s|s.to_str()).context("Invalid snapshot directory")?)?;}
    }
    #[cfg(not(any(unix,windows)))]anyhow::bail!("Private snapshot storage unsupported");
    lease.check_snapshot_storage(path)?;
    let m=std::fs::symlink_metadata(path)?;
    ensure!(m.is_dir()&&!m.file_type().is_symlink(),"Snapshot parent changed");
    Ok(())
}

/// Owner UI and runtime use the identical device-local store. Its exclusive
/// writer lock must be released before launching a competing mutation.
fn prepare_owner_store_path(kind:OwnerKind,lease:&WorkspaceLease)->Result<PathBuf>{
    let path=owner_snapshot_store_path(kind,lease.project_id())?;
    ensure_snapshot_parent(path.parent().context("Snapshot parent unavailable")?,lease,0)?;
    Ok(path)
}
pub fn prepare_default_snapshot_store_path(lease:&WorkspaceLease)->Result<PathBuf>{
    prepare_owner_store_path(OwnerKind::Research,lease)
}
pub fn prepare_default_chat_snapshot_store_path(lease:&WorkspaceLease)->Result<PathBuf>{
    prepare_owner_store_path(OwnerKind::IndependentChat,lease)
}
pub fn open_default_snapshot_store(lease:&WorkspaceLease)->Result<SnapshotStore<Box<dyn SnapshotBackend>>>{
    let path=prepare_default_snapshot_store_path(lease)?;
    crate::workspace_snapshot_routing::open_for_new(&path,lease)
}
pub(crate) fn checkpoint_mutation_at(
    lease:&WorkspaceLease,workspace_root:&Path,literature_root:&Path,receipt:&MutationReceipt,
    guard:&dyn Fn()->bool,store_root:&Path,task_id:Option<Uuid>,result_guard:Option<&ResultGuard>,
)->Result<()>{
    checkpoint_impl(lease,workspace_root,literature_root,receipt,guard,store_root,task_id,result_guard,true)
}
fn checkpoint_impl(
    lease:&WorkspaceLease,workspace_root:&Path,literature_root:&Path,receipt:&MutationReceipt,
    guard:&dyn Fn()->bool,store_root:&Path,task_id:Option<Uuid>,result_guard:Option<&ResultGuard>,native_override:bool,
)->Result<()>{
    ensure!(guard()&&!lease.is_revoked()&&lease.project_id()==receipt.project_id&&
        workspace_root.is_absolute()&&literature_root.is_absolute()&&store_root.is_absolute(),
        "Snapshot scope unavailable");
    let target=RelativePath::new(receipt.target.clone())?;
    // Exempt only the explicitly designated ephemeral scratch subtree, not
    // nested directories named tmp within actual retained results.
    if target.as_str()=="tmp"||target.as_str().starts_with("tmp/"){return Ok(())}
    // The core backend independently checks nonoverlap, no-follow root
    // identity and the same reviewed workspace before creating its store.
    // The lexical checks below add a cheap rejection even before that I/O.
    for root in [workspace_root,literature_root]{
        ensure!(!store_root.starts_with(root)&&!root.starts_with(store_root),"Snapshot storage overlaps source");
    }
    ensure_snapshot_parent(store_root.parent().context("Snapshot parent unavailable")?,lease,0)?;
    let category=match receipt.kind{
        MutationKind::Create|MutationKind::Replace=>SnapshotToolCategory::Write,
        MutationKind::Delete=>SnapshotToolCategory::Delete,
        MutationKind::CreateDirectory=>SnapshotToolCategory::CreateDirectory,
        MutationKind::Restore=>SnapshotToolCategory::Restore,
    };
    let origin=SnapshotOrigin::AgentMutation{task_id,category};
    let policy=result_guard.map(ResultGuard::snapshot_content_guard).transpose()?;
    let version=if native_override{
        let store=SnapshotStore::<NativeSnapshotBackend>::open_native(store_root,lease)?;
        capture_target(store,lease,&target,guard,origin,policy)?
    }else{
        let store=crate::workspace_snapshot_routing::open_for_new(store_root,lease)?;
        capture_target(store,lease,&target,guard,origin,policy)?
    };
    let before=version.manifest.entries.iter().find(|e|e.path==receipt.target)
        .context("Checkpoint did not cover the complete mutation target")?;
    match (&receipt.before_sha256,&before.kind){
        (None,SnapshotEntryKind::Missing)=>{},
        (Some(expected),SnapshotEntryKind::File{sha256,..}) if expected==sha256=>{},
        _=>anyhow::bail!("Checkpoint differs from the exact approved before-state"),
    }
    // This is not a substitute for low-level apply revalidating the original
    // reviewed file identity + parent + exact SHA. A late owner/external
    // change may leave an extra immutable checkpoint, never a clobber.
    ensure!(guard()&&!lease.is_revoked(),"Snapshot scope retired");
    Ok(())
}

fn capture_target<B:SnapshotBackend>(
    mut store:SnapshotStore<B>,lease:&WorkspaceLease,target:&RelativePath,guard:&dyn Fn()->bool,
    origin:SnapshotOrigin,policy:Option<SnapshotContentGuard>,
)->Result<crate::workspace_snapshots::SnapshotVersion>{
    store.set_origin(origin);
    if let Some(policy)=policy{store.set_content_guard(Arc::new(policy));}
    store.capture_paths(lease,std::slice::from_ref(target),guard)
}

pub(crate) fn checkpoint_mutation_scoped(
    lease:&WorkspaceLease,workspace_root:&Path,literature_root:&Path,receipt:&MutationReceipt,
    guard:&dyn Fn()->bool,task_id:Option<Uuid>,result_guard:Option<&ResultGuard>,
)->Result<()>{
    checkpoint_owner_mutation(OwnerKind::Research,lease,workspace_root,literature_root,receipt,guard,task_id,result_guard)
}
pub(crate) fn checkpoint_independent_mutation(
    lease:&WorkspaceLease,workspace_root:&Path,literature_root:&Path,receipt:&MutationReceipt,
    guard:&dyn Fn()->bool,result_guard:Option<&ResultGuard>,
)->Result<()>{
    checkpoint_owner_mutation(OwnerKind::IndependentChat,lease,workspace_root,literature_root,receipt,guard,None,result_guard)
}
fn checkpoint_owner_mutation(
    kind:OwnerKind,lease:&WorkspaceLease,workspace_root:&Path,literature_root:&Path,receipt:&MutationReceipt,
    guard:&dyn Fn()->bool,task_id:Option<Uuid>,result_guard:Option<&ResultGuard>,
)->Result<()>{
    (||{
        let path=RelativePath::new(receipt.target.clone())?;
        if path.as_str()=="tmp"||path.as_str().starts_with("tmp/"){
            ensure!(guard()&&!lease.is_revoked()&&lease.project_id()==receipt.project_id,"Scratch authority retired");
            return Ok(())
        }
        let store=owner_snapshot_store_path(kind,lease.project_id())?;
        checkpoint_impl(lease,workspace_root,literature_root,receipt,guard,&store,task_id,result_guard,false)
    })().map_err(|_error|WorkspaceCheckpointBlocked.into())
}

#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn matching_research_and_chat_uuid_never_share_snapshot_catalog()->Result<()>{
        let id=Uuid::new_v4();
        let research=default_snapshot_store_path(id)?;
        let chat=default_chat_snapshot_store_path(id)?;
        assert_ne!(research,chat);
        assert_eq!(research.parent().unwrap().file_name().unwrap(),"research");
        assert_eq!(chat.parent().unwrap().file_name().unwrap(),"chat");
        assert_eq!(research.file_name(),chat.file_name());
        assert!(default_snapshot_store_path(Uuid::nil()).is_err());
        Ok(())
    }
}
