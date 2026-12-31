//! Device preference routing for the existing owner-scoped snapshot store.
//! Native remains default. LayerFS is expressly admitted and pinned to an
//! immutable endpoint+binary identity before any snapshot is captured. Old
//! snapshots never follow the current default or silently switch backend.
use anyhow::{anyhow,ensure,bail,Context,Result};
use rusqlite::{Connection,OpenFlags,OptionalExtension,params,TransactionBehavior};
use serde::{Deserialize,Serialize};
use sha2::{Digest,Sha256};
use std::{fs,path::{Path,PathBuf},time::Duration};
use uuid::Uuid;
use crate::{layerfs_snapshot_backend::{self as layerfs,Candidate,Engine},study_workspace::WorkspaceLease,workspace_snapshot_settings::{SnapshotPreference,SnapshotSettings,LayerFsEndpoint},workspace_snapshots::{self as snapshots,SnapshotBackend,SnapshotStore,SnapshotManifest,SnapshotVersion,SnapshotHistory,}};

const ROUTING_DIR:&str="workspace-snapshot-backends";
const REGISTRY:&str="endpoints.sqlite";
const APP_ID:i32=0x4c534552;
const NATIVE_ID:&str="native-v1";
#[derive(Clone,Debug,PartialEq,Eq)]pub struct BackendAdmission{pub backend:&'static str,pub version:Option<String>,pub operation_ready:bool}
#[derive(Clone,PartialEq,Eq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]struct EndpointRecord{endpoint:LayerFsEndpoint,fingerprint:String}
impl EndpointRecord{
    fn validate(&self)->Result<()>{self.endpoint.validate()?;ensure!(hex64(&self.fingerprint),"Invalid LayerFS executable fingerprint");Ok(())}
    fn id(&self)->Result<String>{self.validate()?;Ok(hash(&serde_json::to_vec(self)?))}
}
fn hash(data:&[u8])->String{format!("{:x}",Sha256::digest(data))}
fn hex64(data:&str)->bool{data.len()==64&&data.bytes().all(|b|b.is_ascii_digit()||matches!(b,b'a'..=b'f'))}
fn commit66(data:&str)->bool{data.len()==66&&data.bytes().all(|b|b.is_ascii_digit()||matches!(b,b'a'..=b'f'))}
fn candidate(endpoint:&LayerFsEndpoint)->Candidate{match endpoint{
    LayerFsEndpoint::Native{executable}=>Candidate::Native{executable:executable.clone()},LayerFsEndpoint::Wsl{distro,executable,linux_home}=>Candidate::Wsl{distro:distro.clone(),executable:executable.clone(),linux_home:linux_home.clone()},
}}
fn native_home(registry:&Path,endpoint:&LayerFsEndpoint)->Result<PathBuf>{
    // Separate storage for different owner configurations. A replacement of
    // the executable at the same path still requires a new pinned identity;
    // previous snapshots keep the historical exact binary requirement.
    endpoint.validate()?;Ok(registry.join(format!("layerfs-{}",hash(&serde_json::to_vec(endpoint)?))))
}
fn device_root()->Result<PathBuf>{let p=SnapshotSettings::default_path()?;Ok(p.parent().context("Snapshot preference folder unavailable")?.join(ROUTING_DIR))}
fn ordinary_dir(path:&Path,private:bool)->Result<()>{
    let m=fs::symlink_metadata(path)?;ensure!(m.is_dir()&&!m.file_type().is_symlink(),"Snapshot endpoint directory unavailable");
    #[cfg(unix)]{use std::os::unix::fs::MetadataExt;if private{ensure!(m.uid()==unsafe{libc::geteuid()}&&m.mode()&0o777==0o700,"Snapshot endpoint directory must be private");}}
    #[cfg(windows)]{use std::os::windows::fs::MetadataExt;ensure!(m.file_attributes()&0x400==0,"Snapshot endpoint directory is a reparse point");if private{crate::study_workspace::SecretHostDirectory::open(path)?;}}
    #[cfg(not(any(unix,windows)))]{let _=private;bail!("Private endpoint storage unavailable");}Ok(())
}
fn checked_ancestors(path:&Path)->Result<()>{ensure!(path.is_absolute()&&!path.components().any(|c|matches!(c,std::path::Component::ParentDir|std::path::Component::CurDir)),"Invalid endpoint storage root");for p in path.ancestors(){ordinary_dir(p,false)?;}Ok(())}
fn prepare_root(path:&Path)->Result<()>{
    let parent=path.parent().context("Device preference directory unavailable")?;
    if !parent.exists(){
        // Only the fixed device config path, never a research/Agent path.
        #[cfg(unix)]{use std::os::unix::fs::DirBuilderExt;fs::DirBuilder::new().recursive(true).mode(0o700).create(parent)?;}
        #[cfg(windows)]fs::create_dir_all(parent)?;
    }
    checked_ancestors(parent)?;
    if fs::symlink_metadata(path).is_err_and(|e|e.kind()==std::io::ErrorKind::NotFound){
        #[cfg(unix)]{use std::os::unix::fs::DirBuilderExt;let mut b=fs::DirBuilder::new();b.mode(0o700);match b.create(path){Ok(())=>{},Err(e) if e.kind()==std::io::ErrorKind::AlreadyExists=>{},Err(e)=>return Err(e.into())}}
        #[cfg(windows)]{crate::study_workspace::SecretHostDirectory::open(parent)?.create_child(ROUTING_DIR)?;}
    }
    checked_ancestors(path)?;ordinary_dir(path,true)
}
fn private_file(path:&Path)->Result<()> {
    let m=fs::symlink_metadata(path)?;ensure!(m.is_file()&&!m.file_type().is_symlink()&&m.len()<=16*1024*1024,"Invalid endpoint registry");
    #[cfg(unix)]{use std::os::unix::fs::MetadataExt;ensure!(m.uid()==unsafe{libc::geteuid()}&&m.nlink()==1&&m.mode()&0o077==0,"Endpoint registry file is not private");}
    #[cfg(windows)]{use std::os::windows::fs::MetadataExt;ensure!(m.file_attributes()&0x400==0,"Endpoint registry is a reparse point");crate::study_workspace::SecretHostDirectory::open(path.parent().context("Endpoint parent unavailable")?)?.verify_file(path.file_name().and_then(|n|n.to_str()).context("Endpoint filename invalid")?)?;}
    Ok(())
}
fn open_registry(root:&Path,write:bool)->Result<Connection>{
    if write{prepare_root(root)?;}else{checked_ancestors(root)?;ordinary_dir(root,true)?;}
    let path=root.join(REGISTRY);
    if write&&fs::symlink_metadata(&path).is_err_and(|e|e.kind()==std::io::ErrorKind::NotFound){
        let mut o=fs::OpenOptions::new();o.create_new(true).write(true);
        #[cfg(unix)]{use std::os::unix::fs::OpenOptionsExt;o.mode(0o600).custom_flags(libc::O_NOFOLLOW);}
        #[cfg(windows)]{use std::os::windows::fs::OpenOptionsExt;o.custom_flags(windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT);}
        match o.open(&path){Ok(_)=>{},Err(e) if e.kind()==std::io::ErrorKind::AlreadyExists=>{},Err(e)=>return Err(e.into())}
    }
    private_file(&path)?;
    for suffix in ["-journal","-wal","-shm"]{let p=root.join(format!("{REGISTRY}{suffix}"));if fs::symlink_metadata(&p).is_ok(){private_file(&p)?;}}
    let flags=if write{OpenFlags::SQLITE_OPEN_READ_WRITE}else{OpenFlags::SQLITE_OPEN_READ_ONLY};
    let db=Connection::open_with_flags(path,flags|OpenFlags::SQLITE_OPEN_NOFOLLOW)?;db.busy_timeout(Duration::from_millis(750))?;db.pragma_update(None,"trusted_schema","OFF")?;
    let app:i32=db.pragma_query_value(None,"application_id",|r|r.get(0))?;let schema:i32=db.pragma_query_value(None,"user_version",|r|r.get(0))?;
    if write&&app==0&&schema==0{
        let n:i64=db.query_row("SELECT count(*) FROM sqlite_schema WHERE name NOT LIKE 'sqlite_%'",[],|r|r.get(0))?;ensure!(n==0,"Not an endpoint registry");
        db.execute_batch("PRAGMA journal_mode=DELETE;PRAGMA synchronous=FULL;BEGIN IMMEDIATE;CREATE TABLE IF NOT EXISTS endpoint (id TEXT PRIMARY KEY NOT NULL,payload BLOB NOT NULL);PRAGMA application_id=1280525650;PRAGMA user_version=1;COMMIT;")?;
        // App id checked below by explicit query; use the same constant rather
        // than accepting a foreign or partial schema.
    }
    let app:i32=db.pragma_query_value(None,"application_id",|r|r.get(0))?;let schema:i32=db.pragma_query_value(None,"user_version",|r|r.get(0))?;
    ensure!(app==APP_ID&&schema==1,"Unknown snapshot endpoint registry format");Ok(db)
}
fn lookup(root:&Path,id:&str)->Result<EndpointRecord>{
    ensure!(hex64(id),"Invalid backend endpoint pin");let db=open_registry(root,false)?;
    let payload:Vec<u8>=db.query_row("SELECT payload FROM endpoint WHERE id=?1 AND length(payload)<=16384",[id],|r|r.get(0)).optional()?.context("Original LayerFS endpoint unavailable; restore its reviewed device configuration")?;
    let record:EndpointRecord=serde_json::from_slice(&payload)?;ensure!(record.id()?==id,"Snapshot endpoint identity changed");Ok(record)
}
fn record(root:&Path,entry:&EndpointRecord)->Result<String>{
    let id=entry.id()?;let data=serde_json::to_vec(entry)?;ensure!(data.len()<=16384,"Endpoint metadata too large");
    let mut db=open_registry(root,true)?;db.pragma_update(None,"synchronous","FULL")?;
    let tx=db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    tx.execute("INSERT OR IGNORE INTO endpoint(id,payload) VALUES(?1,?2)",params![id,data])?;
    let actual:Vec<u8>=tx.query_row("SELECT payload FROM endpoint WHERE id=?1",[&id],|r|r.get(0))?;
    ensure!(actual==data,"Existing immutable endpoint identity conflicts");tx.commit()?;Ok(id)
}
fn engine(root:&Path,endpoint:&LayerFsEndpoint)->Result<Engine>{Engine::private_default(&candidate(endpoint),native_home(root,endpoint)?)}
fn require_record(root:&Path,entry:&EndpointRecord)->Result<String>{let id=entry.id()?;ensure!(lookup(root,&id)?==*entry,"LayerFS preference is not admitted; open settings and apply");Ok(id)}
struct PinnedLayerFs{inner:Engine,endpoint_id:String}
impl SnapshotBackend for PinnedLayerFs{
    fn backend_id(&self)->&'static str{layerfs::BACKEND_ID}
    fn private_storage_path(&self)->Option<&Path>{self.inner.private_storage_path()}
    fn save(&mut self,manifest:&SnapshotManifest,staged_tree:&Path,guard:&dyn Fn()->bool)->Result<String>{
        self.inner.admit(false,guard)?;let pin=self.inner.save(manifest,staged_tree,guard)?;
        let commit=pin.strip_prefix("lfs2:").filter(|c|commit66(c)).context("Invalid LayerFS backend pin")?;
        Ok(format!("lfsref:{}:{commit}",self.endpoint_id))
    }
    fn materialize(&mut self,version:&SnapshotVersion,destination:&Path,guard:&dyn Fn()->bool)->Result<()>{
        let (endpoint,commit)=parse_pin(&version.handle)?;ensure!(endpoint==self.endpoint_id,"Original LayerFS endpoint changed");
        self.inner.admit(false,guard)?;let mut original=version.clone();original.handle=format!("lfs2:{commit}");self.inner.materialize(&original,destination,guard)
    }
}
fn parse_pin(pin:&str)->Result<(&str,&str)>{let (endpoint,commit)=pin.strip_prefix("lfsref:").and_then(|s|s.split_once(':')).ok_or_else(||anyhow!("Missing original LayerFS endpoint pin; no unsafe migration or fallback"))?;ensure!(hex64(endpoint)&&commit66(commit),"Invalid immutable LayerFS pin");Ok((endpoint,commit))}

/// No mutation: verifies selected binary, and if an activation already exists,
/// its exact pinned device endpoint + local SQLite store. `operation_ready`
/// is false for a newly selected executable, never a promise of activation.
pub fn probe_preference(preference:&SnapshotPreference)->Result<BackendAdmission>{probe_at(&device_root()?,preference)}
fn probe_at(root:&Path,preference:&SnapshotPreference)->Result<BackendAdmission>{
    preference.validate()?;
    match preference{SnapshotPreference::Native=>Ok(BackendAdmission{backend:NATIVE_ID,version:None,operation_ready:true}),SnapshotPreference::LayerFs{endpoint}=>{
        let probe=layerfs::probe(&candidate(endpoint))?;
        let entry=EndpointRecord{endpoint:endpoint.clone(),fingerprint:probe.fingerprint};
        let ready=require_record(root,&entry).is_ok()&&engine(root,endpoint).is_ok_and(|e|e.binary_fingerprint()==entry.fingerprint&&e.admit(false,&||true).is_ok());
        Ok(BackendAdmission{backend:layerfs::BACKEND_ID,version:Some(probe.version),operation_ready:ready})
    }}
}
/// Explicit owner Apply. Initialize only the selected private local store,
/// register its immutable endpoint+binary identity, then CAS the preference.
/// A failed CAS leaves a harmless admitted private endpoint; it does not
/// report a changed default, overwrite data, or move historical snapshots.
pub fn activate_preference(old:&SnapshotSettings,next:SnapshotPreference)->Result<SnapshotSettings>{
    let location=SnapshotSettings::default_path()?;let root=device_root()?;
    activate_at(&root,&location,old,next)
}
fn activate_at(root:&Path,settings_path:&Path,old:&SnapshotSettings,next:SnapshotPreference)->Result<SnapshotSettings>{
    next.validate()?;ensure!(SnapshotSettings::load(settings_path)?==*old,"Snapshot preference changed; reopen and retry");
    if let SnapshotPreference::LayerFs{endpoint}=&next{
        prepare_root(root)?;let e=engine(root,endpoint)?;
        e.admit(true,&||true)?;
        let entry=EndpointRecord{endpoint:endpoint.clone(),fingerprint:e.binary_fingerprint().to_owned()};record(root,&entry)?;
    }
    old.save(settings_path,next)
}

pub type DynamicStore=SnapshotStore<Box<dyn SnapshotBackend>>;
fn native(root:&Path,lease:&WorkspaceLease)->Result<DynamicStore>{
    let backend:Box<dyn SnapshotBackend>=Box::new(snapshots::open_native_backend(root,lease)?);SnapshotStore::open(root,lease,backend)
}
fn check_device_boundary(device:&Path,lease:&WorkspaceLease)->Result<()>{
    checked_ancestors(device).map_err(|_|anyhow!("LayerFS endpoint registry is unavailable; apply its exact device settings"))?;
    ordinary_dir(device,true).map_err(|_|anyhow!("LayerFS endpoint registry is not private"))?;lease.check_snapshot_storage(device)
}
fn open_new_at(device:&Path,root:&Path,lease:&WorkspaceLease,preference:&SnapshotPreference)->Result<DynamicStore>{
    preference.validate()?;match preference{
        SnapshotPreference::Native=>native(root,lease),
        SnapshotPreference::LayerFs{endpoint}=>{
            check_device_boundary(device,lease)?;
            let e=engine(device,endpoint)?;let entry=EndpointRecord{endpoint:endpoint.clone(),fingerprint:e.binary_fingerprint().into()};
            let endpoint_id=require_record(device,&entry).map_err(|_|anyhow!("LayerFS selected but not admitted; reapply settings for the exact executable"))?;
            if let Some(path)=e.private_storage_path(){lease.check_snapshot_storage(path)?;}
            e.admit(false,&||true)?;
            snapshots::prepare_snapshot_catalog(root,lease)?;
            let backend:Box<dyn SnapshotBackend>=Box::new(PinnedLayerFs{inner:e,endpoint_id});SnapshotStore::open(root,lease,backend)
        }
    }
}
/// Resolve the current preference at every checkpoint, refusing a selected
/// but unavailable backend instead of silently using another storage engine.
pub fn open_for_new(root:&Path,lease:&WorkspaceLease)->Result<DynamicStore>{let settings=SnapshotSettings::load_device()?;open_new_at(&device_root()?,root,lease,&settings.preference)}
/// Read history without any LayerFS executable or storage admission. Does not
/// create a catalog, inspect a workspace, or require a live Agent lease.
pub fn open_history(root:&Path,project_id:Uuid)->Result<SnapshotHistory>{SnapshotHistory::open(root,project_id)}
fn open_version_at(device:&Path,root:&Path,lease:&WorkspaceLease,id:Uuid)->Result<DynamicStore>{
    let version=SnapshotHistory::open(root,lease.project_id())?.version(id)?;
    match version.backend.as_str(){
        NATIVE_ID=>native(root,lease),
        layerfs::BACKEND_ID=>{
            let (endpoint_id,_)=parse_pin(&version.handle)?;check_device_boundary(device,lease)?;
            let entry=lookup(device,endpoint_id)?;let e=engine(device,&entry.endpoint)?;
            ensure!(e.binary_fingerprint()==entry.fingerprint,"Original LayerFS executable changed; restore the exact admitted component");
            if let Some(path)=e.private_storage_path(){lease.check_snapshot_storage(path)?;}
            e.admit(false,&||true)?;let backend:Box<dyn SnapshotBackend>=Box::new(PinnedLayerFs{inner:e,endpoint_id:endpoint_id.into()});
            SnapshotStore::open(root,lease,backend)
        }
        _=>bail!("Original snapshot backend is unsupported; no fallback or history rewrite"),
    }
}
/// Open the backend that actually produced the selected immutable version,
/// independent of subsequent changes to the owner default. Keep the returned
/// catalog/store alive for exact restore preview and Apply.
pub fn open_for_version(root:&Path,lease:&WorkspaceLease,id:Uuid)->Result<DynamicStore>{open_version_at(&device_root()?,root,lease,id)}

#[cfg(test)]mod tests{
    use super::*;
    #[test]fn pin_contains_no_private_path_and_rejects_legacy_or_wrong_lengths(){
        let endpoint="a".repeat(64);let commit="b".repeat(66);let pin=format!("lfsref:{endpoint}:{commit}");assert_eq!(parse_pin(&pin).unwrap(),(endpoint.as_str(),commit.as_str()));assert!(parse_pin(&format!("lfs2:{commit}")).is_err());assert!(parse_pin(&format!("lfsref:/home/user:{commit}")).is_err());
    }
    #[cfg(unix)]#[test]fn registry_retains_old_endpoint_and_checks_exact_executable_identity(){
        let dir=tempfile::tempdir().unwrap();let root=dir.path().join(ROUTING_DIR);let first=EndpointRecord{endpoint:LayerFsEndpoint::Native{executable:PathBuf::from("/private/first/layerfs")},fingerprint:"a".repeat(64)};
        let second=EndpointRecord{endpoint:LayerFsEndpoint::Native{executable:PathBuf::from("/private/second/layerfs")},fingerprint:"b".repeat(64)};
        let id1=record(&root,&first).unwrap();let id2=record(&root,&second).unwrap();assert_ne!(id1,id2);assert_eq!(lookup(&root,&id1).unwrap().fingerprint,first.fingerprint);assert_eq!(lookup(&root,&id2).unwrap().fingerprint,second.fingerprint);
        let mut changed=first.clone();changed.fingerprint="c".repeat(64);assert!(require_record(&root,&changed).is_err());assert_eq!(record(&root,&first).unwrap(),id1);
    }
    #[cfg(target_os="linux")]
    #[test]fn actual_catalog_routes_old_layerfs_version_after_switching_to_native()->Result<()>{
        use std::os::unix::fs::DirBuilderExt;
        use crate::study_workspace::{WorkspaceRootReview,WorkspaceRights,RelativePath};
        let dir=tempfile::tempdir_in(std::env::current_dir()?)?;
        let workspace=dir.path().join("workspace");let library=dir.path().join("library");
        for p in [&workspace,&library]{fs::DirBuilder::new().mode(0o700).create(p)?;}
        let root=dir.path().join("catalog");let device=dir.path().join(ROUTING_DIR);let settings_path=dir.path().join("settings.sqlite");
        let lease=WorkspaceRootReview::new(Uuid::new_v4(),&workspace,&library)?.approve(true,WorkspaceRights::ALL)?;
        fs::write(workspace.join("paper.txt"),b"initial paper")?;fs::create_dir(workspace.join("empty"))?;
        let old=SnapshotSettings::load(&settings_path)?;assert_eq!(old.preference,SnapshotPreference::Native);
        let mut initial=open_new_at(&device,&root,&lease,&old.preference)?;
        let first=initial.capture(&lease,&||true)?;assert_eq!(first.backend,NATIVE_ID);drop(initial);
        let executable=dir.path().join("layerfs-fixture");layerfs::write_cli_fixture(&executable);
        let preference=SnapshotPreference::LayerFs{endpoint:LayerFsEndpoint::Native{executable:executable.clone()}};
        assert!(!probe_at(&device,&preference)?.operation_ready);assert!(open_new_at(&device,&root,&lease,&preference).is_err());
        let active=activate_at(&device,&settings_path,&old,preference.clone())?;
        assert!(probe_at(&device,&preference)?.operation_ready);assert_eq!(active.preference,preference);
        let mut store=open_new_at(&device,&root,&lease,&active.preference)?;
        let layer=store.capture(&lease,&||true)?;assert_eq!(layer.backend,layerfs::BACKEND_ID);assert!(parse_pin(&layer.handle).is_ok());drop(store);
        // Changing default does not alter the stored endpoint or commit.
        let switched=activate_at(&device,&settings_path,&active,SnapshotPreference::Native)?;
        fs::write(workspace.join("paper.txt"),b"revision two")?;
        let mut new=open_new_at(&device,&root,&lease,&switched.preference)?;
        let second=new.capture(&lease,&||true)?;assert_eq!(second.backend,NATIVE_ID);drop(new);
        let mut prior=open_version_at(&device,&root,&lease,layer.manifest.snapshot_id)?;
        let p=RelativePath::new("paper.txt")?;
        let preview=prior.preview_restore(&lease,layer.manifest.snapshot_id,&[p.clone()],&||true)?;
        prior.apply_restore(&lease,preview,true,&||true)?;drop(prior);
        assert_eq!(fs::read(workspace.join("paper.txt"))?,b"initial paper");assert!(workspace.join("empty").is_dir());
        let history=open_history(&root,lease.project_id())?;
        assert_eq!(history.version(layer.manifest.snapshot_id)?.handle,layer.handle);
        assert_eq!(history.version(second.manifest.snapshot_id)?.backend,NATIVE_ID);drop(history);
        // Disappeared or changed LayerFS never falls back to a Native payload.
        fs::write(&executable,b"not the previously admitted executable")?;
        assert!(open_version_at(&device,&root,&lease,layer.manifest.snapshot_id).is_err());
        assert!(open_new_at(&device,&root,&lease,&preference).is_err());
        assert!(open_version_at(&device,&root,&lease,first.manifest.snapshot_id).is_ok());
        assert_eq!(fs::read(workspace.join("paper.txt"))?,b"initial paper");
        Ok(())
    }

}
