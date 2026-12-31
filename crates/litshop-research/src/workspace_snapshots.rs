//! Host-owned immutable workspace snapshots. The backend only stores vetted
//! content; it never receives a live workspace or grants Agent tool authority.
//! Native rollback is a guarded sequence of individual lease mutations, not
//! an atomic whole-tree replacement or task-specific writable filesystem.
use crate::study_workspace::{EntryKind, RelativePath, WorkspaceLease, WorkspaceSnapshotStat, SnapshotFileSource, WriteExpectation, MAX_ARCHIVE_FILE_BYTES, MAX_LIST_ENTRIES};
use crate::execution_secrets::SecretMatcher;
pub use crate::study_workspace::SnapshotFileMetadata;
use unicode_normalization::UnicodeNormalization;
use anyhow::{bail, ensure, Context, Result};
use litshop_sync::workspace_webdav::{WorkspaceDependencyLink};
use rusqlite::{params, Connection, OpenFlags};
use serde::{Deserialize, Serialize};
use sha2::{Digest,Sha256};
use std::{collections::{BTreeMap,BTreeSet}, fs::{self, File, OpenOptions}, io::{Read,Write}, path::{Path,PathBuf},sync::Arc};
use uuid::Uuid;
use zeroize::Zeroizing;

const MAX_ENTRIES:usize=litshop_sync::workspace_webdav::MAX_WORKSPACE_SNAPSHOT_ENTRIES;
const MAX_TOTAL:u64=100*1024*1024*1024;
const MAX_MANIFEST:usize=128*1024*1024;
const CATALOG:&str="snapshots.sqlite3";
const LOCK:&str="snapshots.lock";
const MAX_HANDLE:usize=1024;

#[derive(Clone,Debug,PartialEq,Eq,Serialize,Deserialize)]
#[serde(rename_all="snake_case")]
pub enum SnapshotScope { EntireWorkspace, Paths(Vec<String>) }
#[derive(Clone,Debug,PartialEq,Eq,Serialize,Deserialize)]
#[serde(rename_all="snake_case")]
pub enum SnapshotToolCategory{Write,Delete,CreateDirectory,Restore}
#[derive(Clone,Debug,PartialEq,Eq,Serialize,Deserialize)]
#[serde(tag="kind",rename_all="snake_case",deny_unknown_fields)]
pub enum SnapshotOrigin{
    Manual,
    AgentMutation{task_id:Option<Uuid>,category:SnapshotToolCategory},
    AgentRun{task_id:Option<Uuid>},
    RestoreSafety{snapshot_id:Uuid},
}
#[derive(Clone,Debug,PartialEq,Eq,Serialize,Deserialize)]
#[serde(tag="kind",rename_all="snake_case",deny_unknown_fields)]
pub enum SnapshotEntryKind {
    File { bytes:u64, sha256:String },
    Directory,
    DependencyLink{link:WorkspaceDependencyLink},
    Missing,
}
#[derive(Clone,Debug,PartialEq,Eq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SnapshotEntry { pub path:String,pub kind:SnapshotEntryKind }
#[derive(Clone,Debug,PartialEq,Eq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SnapshotManifest {
    pub project_id:Uuid,pub snapshot_id:Uuid,pub scope:SnapshotScope,pub entries:Vec<SnapshotEntry>,
    /// Metadata is host-owned; private payload files deliberately retain the
    /// safe staging mode. Missing on v1 snapshots, preserving the old digest.
    #[serde(default,skip_serializing_if="BTreeMap::is_empty")]
    pub file_metadata:BTreeMap<String,SnapshotFileMetadata>,
}
#[derive(Clone,Debug,PartialEq,Eq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SnapshotVersion {
    pub manifest:SnapshotManifest,pub manifest_sha256:String,pub backend:String,pub handle:String,
}

/// Backends own their store; a handle is only an immutable pin within that
/// backend. No path supplied by an Agent enters these methods.
pub trait SnapshotBackend {
    fn backend_id(&self)->&'static str;
    fn private_storage_path(&self)->Option<&Path>{None}
    fn save(&mut self,manifest:&SnapshotManifest,staged_tree:&Path,guard:&dyn Fn()->bool)->Result<String>;
    fn materialize(&mut self,version:&SnapshotVersion,destination:&Path,guard:&dyn Fn()->bool)->Result<()>;
}
impl<T:SnapshotBackend+?Sized> SnapshotBackend for Box<T> {
    fn backend_id(&self)->&'static str{(**self).backend_id()}
    fn private_storage_path(&self)->Option<&Path>{(**self).private_storage_path()}
    fn save(&mut self,m:&SnapshotManifest,t:&Path,g:&dyn Fn()->bool)->Result<String>{(**self).save(m,t,g)}
    fn materialize(&mut self,v:&SnapshotVersion,d:&Path,g:&dyn Fn()->bool)->Result<()>{(**self).materialize(v,d,g)}
}
fn current(g:&dyn Fn()->bool)->Result<()> {ensure!(g(),"snapshot cancelled or revoked");Ok(())}
fn valid_hash(s:&str)->bool{s.len()==64&&s.bytes().all(|b|b.is_ascii_digit()||(b'a'..=b'f').contains(&b))}
pub fn snapshot_path_allowed(path:&str)->bool{
    RelativePath::new(path).is_ok()&&if path==".agents"{true}else{
        let p=if let Some(p)=path.strip_prefix(".agents/"){
            if !["tools","skills","workflows","rules"].iter().any(|s|p==*s||p.starts_with(&format!("{s}/"))){return false} p
        }else{path};
        litshop_sync::workspace_webdav::validate_workspace_snapshot_path(p).is_ok()
    }
}
fn is_below(p:&str,root:&str)->bool {p==root||p.strip_prefix(root).is_some_and(|tail|tail.starts_with('/'))}
fn parent(p:&str)->Option<&str>{p.rsplit_once('/').map(|(p,_)|p)}
pub fn validate_manifest(m:&SnapshotManifest)->Result<()> {
    ensure!(!m.project_id.is_nil()&&!m.snapshot_id.is_nil()&&m.entries.len()<=MAX_ENTRIES,"invalid snapshot identity or inventory");
    if let SnapshotScope::Paths(paths)=&m.scope{
        ensure!(!paths.is_empty()&&paths.len()<=MAX_ENTRIES&&paths.windows(2).all(|v|v[0]<v[1])&&paths.iter().all(|p|snapshot_path_allowed(p)),"invalid snapshot scope");
    }
    let mut total=0u64;
    let mut prior=None::<&str>;
    let mut entries:BTreeMap<&str,&SnapshotEntryKind>=BTreeMap::new();let mut folds=BTreeSet::new();
    let mut files=Vec::new();let mut dirs=Vec::new();let mut links=Vec::new();
    for e in &m.entries {
        ensure!(snapshot_path_allowed(&e.path)&&prior.is_none_or(|p|p<e.path.as_str()),"invalid or duplicate snapshot entry");
        ensure!(folds.insert(e.path.nfkc().collect::<String>().to_lowercase()),"portable snapshot path collision");
        prior=Some(&e.path);
        if let SnapshotScope::Paths(paths)=&m.scope{
            ensure!(paths.iter().any(|p|is_below(&e.path,p)||matches!(&e.kind,SnapshotEntryKind::Directory)&&is_below(p,&e.path)),"snapshot entry outside reviewed scope");
        }
        if let Some(p)=parent(&e.path){
            ensure!(entries.get(p).is_some_and(|k|matches!(**k,SnapshotEntryKind::Directory))||
                matches!(&e.kind,SnapshotEntryKind::Missing),"snapshot parent not a directory");
        }
        match &e.kind {
            SnapshotEntryKind::File{bytes,sha256}=>{
                ensure!(*bytes<=MAX_ARCHIVE_FILE_BYTES&&valid_hash(sha256),"invalid snapshot file");
                total=total.checked_add(*bytes).context("snapshot size overflow")?;
                ensure!(total<=MAX_TOTAL,"snapshot too large");files.push(e.path.clone());
            }
            SnapshotEntryKind::Directory=>dirs.push(e.path.clone()),
            SnapshotEntryKind::DependencyLink{link}=>{
                ensure!(link.relative_path==e.path,"snapshot link identity mismatch");links.push(link.clone());
            }
            SnapshotEntryKind::Missing=>ensure!(matches!(&m.scope,SnapshotScope::Paths(paths) if paths.binary_search(&e.path).is_ok()),"missing marker outside exact scope"),
        }
        entries.insert(e.path.as_str(),&e.kind);
    }
    if let SnapshotScope::Paths(paths)=&m.scope {ensure!(paths.iter().all(|p|entries.contains_key(p.as_str())),"snapshot missing reviewed path")}
    litshop_sync::workspace_webdav::validate_dependency_links(&links,&dirs,&files)?;
    ensure!(m.file_metadata.len()<=files.len(),"metadata inventory exceeds file inventory");
    for (path,metadata) in &m.file_metadata{
        ensure!(entries.get(path.as_str()).is_some_and(|k|matches!(**k,SnapshotEntryKind::File{..})),
            "snapshot metadata references a non-file path");
        metadata.validate()?;
    }
    Ok(())
}
pub fn manifest_digest(m:&SnapshotManifest)->Result<String>{
    validate_manifest(m)?;let data=serde_json::to_vec(m)?;
    ensure!(data.len()<=MAX_MANIFEST,"snapshot metadata too large");Ok(format!("{:x}",Sha256::digest(data)))
}
fn ordinary_dir(path:&Path)->Result<fs::Metadata>{
    let m=fs::symlink_metadata(path)?;ensure!(m.is_dir()&&!m.file_type().is_symlink(),"invalid snapshot directory");
    #[cfg(windows)]{use std::os::windows::fs::MetadataExt;ensure!(m.file_attributes()&0x400==0,"snapshot reparse point");}
    Ok(m)
}
fn check_ancestors(path:&Path)->Result<()>{
    ensure!(path.is_absolute()&&!path.components().any(|c|matches!(c,std::path::Component::ParentDir|std::path::Component::CurDir)),"invalid snapshot root");
    for p in path.ancestors(){ordinary_dir(p)?;}Ok(())
}
fn secure_dir_create(path:&Path)->Result<()>{
    #[cfg(unix)]{use std::os::unix::fs::DirBuilderExt;fs::DirBuilder::new().mode(0o700).create(path)?;}
    #[cfg(windows)]{
        let parent=crate::study_workspace::SecretHostDirectory::open(path.parent().context("snapshot parent unavailable")?)?;
        parent.create_child(path.file_name().and_then(|p|p.to_str()).context("snapshot directory name invalid")?)?;
    }
    #[cfg(not(any(unix,windows)))]bail!("private snapshot directory unavailable");
    Ok(())
}
struct PrivateRoot {
    path:PathBuf,
    #[cfg(unix)] identity:(u64,u64),
    #[cfg(windows)] identity:crate::study_workspace::SecretHostDirectory,
}
impl PrivateRoot{
    fn open(path:&Path)->Result<Self>{
        check_ancestors(path)?;
        #[cfg(unix)]{
            use std::os::unix::fs::MetadataExt;
            let m=ordinary_dir(path)?;
            ensure!(m.mode()&0o777==0o700&&m.uid()==unsafe{libc::geteuid()},"snapshot root must be private and owner-owned");
            Ok(Self{path:path.to_owned(),identity:(m.dev(),m.ino())})
        }
        #[cfg(windows)]{Ok(Self{path:path.into(),identity:crate::study_workspace::SecretHostDirectory::open(path)?})}
        #[cfg(not(any(unix,windows)))]{bail!("private snapshot storage unavailable")}
    }
    fn verify(&self)->Result<()>{
        let now=Self::open(&self.path)?;
        #[cfg(unix)]ensure!(now.identity==self.identity,"snapshot root identity changed");
        #[cfg(windows)]self.identity.verify(&self.path)?;
        let _=now;Ok(())
    }
}
fn create_file(path:&Path)->Result<File>{
    let mut o=OpenOptions::new();o.create_new(true).write(true).read(true);
    #[cfg(unix)]{use std::os::unix::fs::OpenOptionsExt;o.mode(0o600).custom_flags(libc::O_NOFOLLOW);}
    #[cfg(windows)]{use std::os::windows::fs::OpenOptionsExt;o.custom_flags(windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT);}
    Ok(o.open(path)?)
}
fn read_file(path:&Path)->Result<File>{
    let m=fs::symlink_metadata(path)?;
    ensure!(m.is_file()&&!m.file_type().is_symlink(),"invalid snapshot payload");
    let mut o=OpenOptions::new();o.read(true);
    #[cfg(unix)]{
        use std::os::unix::fs::{MetadataExt,OpenOptionsExt};
        ensure!(m.nlink()==1&&m.mode()&0o077==0&&m.uid()==unsafe{libc::geteuid()},"snapshot payload not private ordinary file");
        o.custom_flags(libc::O_NOFOLLOW);
    }
    #[cfg(windows)]{
        use std::os::windows::fs::{MetadataExt,OpenOptionsExt};
        ensure!(m.file_attributes()&0x400==0,"reparse snapshot payload");
        o.custom_flags(windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT);
        let d=crate::study_workspace::SecretHostDirectory::open(path.parent().context("snapshot payload parent unavailable")?)?;
        d.verify_file(path.file_name().and_then(|p|p.to_str()).context("snapshot filename invalid")?)?;
    }
    let f=o.open(path)?;let n=f.metadata()?;
    ensure!(n.is_file()&&n.len()==m.len(),"snapshot payload changed");
    #[cfg(unix)]{use std::os::unix::fs::MetadataExt;ensure!(n.dev()==m.dev()&&n.ino()==m.ino()&&n.nlink()==1,"snapshot payload identity changed");}
    Ok(f)
}
fn hash_copy(mut input:File,mut output:impl Write,limit:u64,guard:&dyn Fn()->bool)->Result<(u64,String)>{
    let mut h=Sha256::new();let mut count=0;let mut buf=[0u8;64*1024];
    loop{current(guard)?;let n=input.read(&mut buf)?;if n==0{break}count+=n as u64;ensure!(count<=limit,"snapshot payload length exceeded");h.update(&buf[..n]);output.write_all(&buf[..n])?;}
    Ok((count,format!("{:x}",h.finalize())))
}
fn tree_visit(root:&Path,relative:&str,m:&BTreeMap<&str,&SnapshotEntryKind>,seen:&mut BTreeSet<String>,guard:&dyn Fn()->bool)->Result<()>{
    current(guard)?;
    ordinary_dir(&root.join(relative))?;
    for item in fs::read_dir(root.join(relative))?{
        current(guard)?;let item=item?;
        let name=item.file_name();let name=name.to_str().context("snapshot payload path not UTF-8")?;
        let path=if relative.is_empty(){name.to_owned()}else{format!("{relative}/{name}")};
        ensure!(seen.len()<MAX_ENTRIES&&seen.insert(path.clone()),"snapshot payload inventory exceeded");
        match m.get(path.as_str()).context("unreviewed snapshot payload")? {
            SnapshotEntryKind::Directory=>tree_visit(root,&path,m,seen,guard)?,
            SnapshotEntryKind::File{bytes,sha256}=>{
                let (len,digest)=hash_copy(read_file(&root.join(&path))?,std::io::sink(),*bytes,guard)?;
                ensure!(len==*bytes&&digest==*sha256,"snapshot payload mismatch");
            }
            _=>bail!("non-file snapshot record has unexpected payload"),
        }
    }
    Ok(())
}
pub fn verify_materialized_tree(manifest:&SnapshotManifest,root:&Path,guard:&dyn Fn()->bool)->Result<()>{
    validate_manifest(manifest)?;check_ancestors(root)?;
    let m:BTreeMap<_,_>=manifest.entries.iter().map(|e|(e.path.as_str(),&e.kind)).collect();
    let mut seen=BTreeSet::new();tree_visit(root,"",&m,&mut seen,guard)?;
    ensure!(seen.len()==m.values().filter(|e|matches!(e,SnapshotEntryKind::File{..}|SnapshotEntryKind::Directory)).count(),"snapshot payload incomplete");Ok(())
}
fn sync_dir(path:&Path)->Result<()> {#[cfg(unix)] File::open(path)?.sync_all()?;let _=path;Ok(())}
fn rename_noreplace(from:&Path,to:&Path)->std::io::Result<()>{
    #[cfg(target_os="linux")]{
        use std::{ffi::CString,os::unix::ffi::OsStrExt};
        let from=CString::new(from.as_os_str().as_bytes())?;let to=CString::new(to.as_os_str().as_bytes())?;
        if unsafe{libc::syscall(libc::SYS_renameat2,libc::AT_FDCWD,from.as_ptr(),libc::AT_FDCWD,to.as_ptr(),libc::RENAME_NOREPLACE)}!=0{
            return Err(std::io::Error::last_os_error())
        }Ok(())
    }
    #[cfg(windows)]{
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Storage::FileSystem::{MoveFileExW,MOVEFILE_WRITE_THROUGH};
        let from:Vec<u16>=from.as_os_str().encode_wide().chain(Some(0)).collect();
        let to:Vec<u16>=to.as_os_str().encode_wide().chain(Some(0)).collect();
        if unsafe{MoveFileExW(from.as_ptr(),to.as_ptr(),MOVEFILE_WRITE_THROUGH)}==0{return Err(std::io::Error::last_os_error())}Ok(())
    }
    #[cfg(not(any(target_os="linux",windows)))]{let _=(from,to);Err(std::io::Error::other("atomic snapshot publication unavailable"))}
}
fn copy_tree(m:&SnapshotManifest,source:&Path,dest:&Path,guard:&dyn Fn()->bool)->Result<()>{
    validate_manifest(m)?;check_ancestors(source)?;
    ensure!(fs::symlink_metadata(dest).is_err_and(|e|e.kind()==std::io::ErrorKind::NotFound),"snapshot destination already exists");
    secure_dir_create(dest)?;
    for e in &m.entries {
        current(guard)?;
        let to=dest.join(&e.path);
        match &e.kind {
            SnapshotEntryKind::Directory=>secure_dir_create(&to)?,
            SnapshotEntryKind::File{bytes,sha256}=>{
                let mut f=create_file(&to)?;
                let (n,digest)=hash_copy(read_file(&source.join(&e.path))?,&mut f,*bytes,guard)?;
                ensure!(n==*bytes&&digest==*sha256,"snapshot bytes changed");f.sync_all()?;
            }
            _=>{}
        }
    }
    for e in m.entries.iter().rev(){if e.kind==SnapshotEntryKind::Directory{sync_dir(&dest.join(&e.path))?;}}
    sync_dir(dest)?;verify_materialized_tree(m,dest,guard)
}
/// Private immutable native payload trees. No shared writable hard links.
pub struct NativeSnapshotBackend{root:PrivateRoot}
impl NativeSnapshotBackend{
    pub fn open(root:&Path)->Result<Self>{Ok(Self{root:PrivateRoot::open(root)?})}
}
impl SnapshotBackend for NativeSnapshotBackend{
    fn backend_id(&self)->&'static str{"native-v1"}
    fn private_storage_path(&self)->Option<&Path>{Some(&self.root.path)}
    fn save(&mut self,manifest:&SnapshotManifest,stage:&Path,guard:&dyn Fn()->bool)->Result<String>{
        self.root.verify()?;verify_materialized_tree(manifest,stage,guard)?;
        let name=manifest.snapshot_id.to_string();let path=self.root.path.join(&name);
        ensure!(fs::symlink_metadata(&path).is_err_and(|e|e.kind()==std::io::ErrorKind::NotFound),"snapshot already exists");
        // Stage is privately owned by the host and is disposable after save.
        // If on the same filesystem, adopt it without another full tree copy.
        // External backends may choose to retain the staging tree; the host
        // never depends on it after save returns.
        for e in manifest.entries.iter().rev(){if e.kind==SnapshotEntryKind::Directory{sync_dir(&stage.join(&e.path))?;}}
        sync_dir(stage)?;current(guard)?;self.root.verify()?;
        match rename_noreplace(stage,&path){
            Ok(())=>{sync_dir(&self.root.path)?;Ok(name)}
            Err(error)=>{
                // A separately provisioned native root can be on another
                // filesystem. Never fall back on any collision/denial.
                #[cfg(unix)]let cross=error.raw_os_error()==Some(libc::EXDEV);
                #[cfg(windows)]let cross=error.raw_os_error()==Some(17); // ERROR_NOT_SAME_DEVICE
                #[cfg(not(any(unix,windows)))]let cross=false;
                if !cross{return Err(error.into())}
                let tmp=tempfile::Builder::new().prefix(".snapshot-").tempdir_in(&self.root.path)?;
                let staged=tmp.path().join("tree");copy_tree(manifest,stage,&staged,guard)?;
                current(guard)?;self.root.verify()?;
                rename_noreplace(&staged,&path)?;sync_dir(&self.root.path)?;Ok(name)
            }
        }
    }
    fn materialize(&mut self,v:&SnapshotVersion,dest:&Path,guard:&dyn Fn()->bool)->Result<()>{
        self.root.verify()?;
        ensure!(v.backend==self.backend_id()&&v.handle==v.manifest.snapshot_id.to_string()&&v.manifest_sha256==manifest_digest(&v.manifest)?,"snapshot identity changed");
        let root=self.root.path.join(&v.handle);
        verify_materialized_tree(&v.manifest,&root,guard)?;
        copy_tree(&v.manifest,&root,dest,guard)
    }
}

/// An owner-held, revision-pinned policy. Implementations must reject on
/// stale/revoked credential state. No secret values are returned by this API.
pub trait SnapshotContentPolicy:Send+Sync{
    fn check_current(&self)->Result<()>;
    fn check_chunk(&self,bytes:&[u8])->Result<()>;
    fn overlap_bytes(&self)->usize;
    fn has_known_matcher(&self)->bool{false}
}
/// Stream content into a private stage with bounded overlap checks. Unknown
/// encodings and arbitrary embedded secrets are not claimed detectable.
struct FilteredWriter<'a,W:Write>{
    dest:W, matcher:Option<&'a SecretMatcher>,policy:Option<&'a dyn SnapshotContentPolicy>,tail:Zeroizing<Vec<u8>>,
}
impl<W:Write> Write for FilteredWriter<'_,W>{
    fn write(&mut self,buf:&[u8])->std::io::Result<usize>{
        let mut scan=Zeroizing::new(Vec::with_capacity(self.tail.len()+buf.len()));
        scan.extend_from_slice(&self.tail);scan.extend_from_slice(buf);
        let text=Zeroizing::new(String::from_utf8_lossy(&scan).into_owned());
        if self.matcher.is_some_and(|m|m.contains_bytes(&scan))
            ||!litshop_plugins::execution_result_guard::potential_credential_spans(&text).is_empty()
            ||self.policy.is_some_and(|p|p.check_current().is_err()||p.check_chunk(&scan).is_err()){
            return Err(std::io::Error::other("snapshot content filter refused payload"))
        }
        let overlap=self.matcher.map(SecretMatcher::max_pattern_bytes).unwrap_or(0).max(self.policy.map(|v|v.overlap_bytes()).unwrap_or(0)).max(8192);
        if overlap>1024*1024{return Err(std::io::Error::other("snapshot content policy exceeds streaming overlap limit"))}
        let retain=overlap.min(scan.len());
        self.tail.clear();self.tail.extend_from_slice(&scan[scan.len()-retain..]);
        self.dest.write_all(buf)?;Ok(buf.len())
    }
    fn flush(&mut self)->std::io::Result<()>{self.dest.flush()}
}
/// Enumerate the reviewed tree without traversing unsafe links.
fn children(lease:&WorkspaceLease,dir:Option<&RelativePath>,guard:&dyn Fn()->bool)->Result<BTreeMap<String,SnapshotEntryKind>> {
    let mut map=BTreeMap::new();let mut after=None;
    loop{
        current(guard)?;
        let page=lease.portable_list_after(dir,after.as_ref(),MAX_LIST_ENTRIES)?;
        ensure!(page.skipped_unsafe==0,"workspace contains an unsafe or unavailable entry");
        for l in page.dependency_links{
            if snapshot_path_allowed(&l.relative_path){ensure!(map.insert(l.relative_path.clone(),SnapshotEntryKind::DependencyLink{link:l}).is_none(),"duplicate workspace link");}
        }
        let more=page.truncated;ensure!(!more||!page.entries.is_empty(),"workspace listing failed to advance");
        for e in page.entries{
            after=Some(RelativePath::new(&e.path)?);
            if !snapshot_path_allowed(&e.path){continue}
            ensure!(map.len()<MAX_ENTRIES,"workspace inventory exceeded");
            let kind=match e.kind{
                EntryKind::Directory=>SnapshotEntryKind::Directory,
                EntryKind::File=>SnapshotEntryKind::File{bytes:e.size.context("workspace file size unavailable")?,sha256:String::new()},
            };
            ensure!(map.insert(e.path,kind).is_none(),"duplicate workspace entry");
        }
        if !more{break}
    }
    Ok(map)
}
fn observe(lease:&WorkspaceLease,path:&str,guard:&dyn Fn()->bool)->Result<(SnapshotEntryKind,Vec<String>)>{
    ensure!(snapshot_path_allowed(path),"invalid snapshot selection");
    let mut ancestors=Vec::new();let mut prefix=String::new();
    let parts:Vec<_>=path.split('/').collect();
    for (i,part) in parts.iter().enumerate(){
        current(guard)?;
        if !prefix.is_empty(){prefix.push('/')}prefix.push_str(part);
        let found=match lease.snapshot_entry(&RelativePath::new(&prefix)?)?{
            WorkspaceSnapshotStat::Directory=>SnapshotEntryKind::Directory,
            WorkspaceSnapshotStat::File(bytes)=>SnapshotEntryKind::File{bytes,sha256:String::new()},
            WorkspaceSnapshotStat::DependencyLink(link)=>SnapshotEntryKind::DependencyLink{link},
            WorkspaceSnapshotStat::Missing=>return Ok((SnapshotEntryKind::Missing,ancestors)),
        };
        if i+1==parts.len(){return Ok((found,ancestors))}
        ensure!(found==SnapshotEntryKind::Directory,"workspace ancestor not an ordinary directory");
        ancestors.push(prefix.clone());
    }
    bail!("invalid snapshot path")
}
fn gather(lease:&WorkspaceLease,scope:&SnapshotScope,g:&dyn Fn()->bool)->Result<BTreeMap<String,SnapshotEntryKind>>{
    fn recurse(lease:&WorkspaceLease,dir:Option<&RelativePath>,out:&mut BTreeMap<String,SnapshotEntryKind>,g:&dyn Fn()->bool)->Result<()>{
        for (path,kind) in children(lease,dir,g)?{
            ensure!(out.len()<MAX_ENTRIES,"workspace inventory exceeded");
            let is_dir=kind==SnapshotEntryKind::Directory;out.insert(path.clone(),kind);
            if is_dir{recurse(lease,Some(&RelativePath::new(path)?),out,g)?;}
        }Ok(())
    }
    let mut out=BTreeMap::new();
    match scope{
        SnapshotScope::EntireWorkspace=>recurse(lease,None,&mut out,g)?,
        SnapshotScope::Paths(paths)=>{
            for p in paths{
                let (e,parents)=observe(lease,p,g)?;
                for parent in parents{out.insert(parent,SnapshotEntryKind::Directory);}
                let is_dir=e==SnapshotEntryKind::Directory;out.insert(p.clone(),e);
                if is_dir{recurse(lease,Some(&RelativePath::new(p)?),&mut out,g)?;}
            }
        }
    }
    ensure!(out.len()<=MAX_ENTRIES,"workspace inventory exceeded");Ok(out)
}
fn normalize_links(entries:&mut BTreeMap<String,SnapshotEntryKind>)->Result<()>{
    let dirs=entries.iter().filter_map(|(p,k)|matches!(k,SnapshotEntryKind::Directory).then(||p.clone())).collect::<Vec<_>>();
    let files=entries.iter().filter_map(|(p,k)|matches!(k,SnapshotEntryKind::File{..}).then(||p.clone())).collect::<Vec<_>>();
    let links=entries.values().filter_map(|k|if let SnapshotEntryKind::DependencyLink{link}=k{Some(link.clone())}else{None}).collect();
    for link in litshop_sync::workspace_webdav::finalize_dependency_links(links,&dirs,&files)?{entries.insert(link.relative_path.clone(),SnapshotEntryKind::DependencyLink{link});}
    Ok(())
}
fn snapshot_stage(lease:&WorkspaceLease,scope:SnapshotScope,dir:&Path,matcher:Option<&SecretMatcher>,policy:Option<&dyn SnapshotContentPolicy>,guard:&dyn Fn()->bool)->Result<SnapshotManifest>{
    lease.check_current()?;current(guard)?;
    let mut entries=gather(lease,&scope,guard)?;
    let mut file_metadata=BTreeMap::new();
    let mut total=0u64;
    for (path,kind) in &mut entries{
        current(guard)?;
        match kind{
            SnapshotEntryKind::Directory=>secure_dir_create(&dir.join(path))?,
            SnapshotEntryKind::File{bytes,sha256}=>{
                total=total.checked_add(*bytes).context("snapshot size overflow")?;
                ensure!(total<=MAX_TOTAL&&*bytes<=MAX_ARCHIVE_FILE_BYTES,"snapshot too large");
                let mut writer=FilteredWriter{dest:create_file(&dir.join(path))?,matcher,policy,tail:Zeroizing::new(Vec::new())};
                let (got,metadata)=lease.snapshot_file_stream(&RelativePath::new(&*path)?,&mut writer,guard)?;
                ensure!(got.total_bytes==*bytes,"workspace changed during checkpoint");
                file_metadata.insert(path.clone(),metadata);
                *sha256=got.sha256;writer.dest.sync_all()?;
            }
            _=>{}
        }
    }
    // Independently check layout and exact bytes again; no atomic OS-wide
    // view is claimed where unmediated same-user processes remain active.
    let mut again=gather(lease,&scope,guard)?;
    normalize_links(&mut entries)?;normalize_links(&mut again)?;
    ensure!(again.len()==entries.len(),"workspace changed during checkpoint");
    for (path,k) in &entries{
        let mut found=again.remove(path).context("workspace inventory changed")?;
        if let SnapshotEntryKind::File{sha256,..}=&mut found{
            let (read,metadata)=lease.snapshot_file_stream(&RelativePath::new(path)?,&mut std::io::sink(),guard)?;
            ensure!(file_metadata.get(path)==Some(&metadata),"workspace metadata changed during checkpoint");
            *sha256=read.sha256;
        }
        ensure!(&found==k,"workspace changed during checkpoint");
    }
    let manifest=SnapshotManifest{project_id:lease.project_id(),snapshot_id:Uuid::new_v4(),scope,entries:entries.into_iter().map(|(path,kind)|SnapshotEntry{path,kind}).collect(),file_metadata};
    verify_materialized_tree(&manifest,dir,guard)?;
    Ok(manifest)
}
#[derive(Clone,Debug,PartialEq,Eq,Serialize)]
pub struct RestoreChange{
    pub path:String,pub before:SnapshotEntryKind,pub after:SnapshotEntryKind,
    pub before_metadata:Option<SnapshotFileMetadata>,pub after_metadata:Option<SnapshotFileMetadata>,
}
pub struct RestorePreview{
    store:Uuid, project:Uuid, snapshot:Uuid, current:Vec<RestoreChange>, unsupported:Vec<String>,
}
impl RestorePreview {
    pub fn changes(&self)->&[RestoreChange]{&self.current}
    pub fn unsupported(&self)->&[String]{&self.unsupported}
    pub fn snapshot_id(&self)->Uuid{self.snapshot}
}
#[derive(Clone,Debug,Serialize)]
pub struct RestoreReceipt{pub operation_id:Uuid,pub restored_snapshot:Uuid,pub recovery_snapshot:Uuid,pub changed_paths:Vec<String>}
#[derive(Clone,Debug,Serialize)]
pub struct RestoreOperation{pub operation_id:Uuid,pub restored_snapshot:Uuid,pub recovery_snapshot:Uuid,pub state:String}
#[derive(Clone,Debug,Serialize)]
pub struct SnapshotSummary{pub snapshot_id:Uuid,pub created_ms:i64,pub files:i64,pub directories:i64,pub bytes:i64,pub backend:String,pub origin:Option<SnapshotOrigin>,pub known_matcher:Option<bool>}
/// Device-local owner catalog, with an exclusive writer lock and immutable
/// manifest per version. Recovery receipts survive interrupted restores.
pub struct SnapshotStore<B:SnapshotBackend>{
    root:PrivateRoot, db:Connection,_lock:File,backend:B,project:Uuid,identity:Uuid,matcher:Option<Arc<SecretMatcher>>,policy:Option<Arc<dyn SnapshotContentPolicy>>,origin:SnapshotOrigin,
}
fn catalog_version(db:&Connection,project:Uuid,id:Uuid)->Result<SnapshotVersion>{
        let (blob,digest,backend,handle):(Vec<u8>,String,String,String)=db.query_row(
            "SELECT manifest,digest,backend,handle FROM versions WHERE id=?1 AND project=?2 AND length(manifest)<=?3",
            params![id.to_string(),project.to_string(),MAX_MANIFEST as i64],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?)))?;
        let manifest:SnapshotManifest=serde_json::from_slice(&blob)?;
        ensure!(manifest.snapshot_id==id&&manifest.project_id==project&&manifest_digest(&manifest)?==digest,"snapshot catalog integrity failure");
        Ok(SnapshotVersion{manifest,manifest_sha256:digest,backend,handle})
    }

fn has_version_column(db:&Connection,column:&str)->Result<bool>{
    Ok(db.query_row("SELECT count(*) FROM pragma_table_info('versions') WHERE name=?1",[column],|r|r.get::<_,i64>(0))?==1)
}
fn catalog_recent(db:&Connection,project:Uuid,limit:usize)->Result<Vec<SnapshotSummary>>{
    ensure!((1..=256).contains(&limit),"invalid snapshot page");
    // Only fixed SQL identifiers selected from the known schema.
    let origin_col=if has_version_column(db,"origin")?{"origin"}else{"NULL"};
    let matcher_col=if has_version_column(db,"known_matcher")?{"known_matcher"}else{"NULL"};
    let query=format!("SELECT id,created_ms,files,directories,bytes,backend,{origin_col},{matcher_col} FROM versions WHERE project=?1 ORDER BY created_ms DESC,id DESC LIMIT ?2");
    let mut stmt=db.prepare(&query)?;
    let rows=stmt.query_map(params![project.to_string(),limit as i64],|r|
        Ok((r.get::<_,String>(0)?,r.get::<_,i64>(1)?,r.get::<_,i64>(2)?,r.get::<_,i64>(3)?,r.get::<_,i64>(4)?,
            r.get::<_,String>(5)?,r.get::<_,Option<Vec<u8>>>(6)?,r.get::<_,Option<bool>>(7)?)))?;
    rows.map(|row|{
        let (id,created_ms,files,directories,bytes,backend,origin,known_matcher)=row?;
        ensure!(created_ms>=0&&files>=0&&directories>=0&&bytes>=0,"invalid snapshot summary");
        let origin=match origin{Some(bytes)=>{ensure!(bytes.len()<=1024,"invalid snapshot origin");Some(serde_json::from_slice(&bytes)?)},None=>None};
        Ok(SnapshotSummary{snapshot_id:Uuid::parse_str(&id)?,created_ms,files,directories,bytes,backend,origin,known_matcher})
    }).collect()
}
fn catalog_restore_operations(db:&Connection)->Result<Vec<RestoreOperation>>{
        let mut stmt=db.prepare("SELECT id,target,recovery,state FROM restores ORDER BY rowid DESC LIMIT 256")?;
        let rows=stmt.query_map([],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?,r.get::<_,String>(3)?)))?;
        rows.map(|r|{let (id,t,rec,state)=r?;Ok(RestoreOperation{operation_id:Uuid::parse_str(&id)?,restored_snapshot:Uuid::parse_str(&t)?,recovery_snapshot:Uuid::parse_str(&rec)?,state})}).collect()
    }
/// Read-only owner history; no workspace lease, backend invocation, snapshot
/// creation or authorization. Active writer transactions may yield busy.
pub struct SnapshotHistory{root:PrivateRoot,db:Connection,project:Uuid}
impl SnapshotHistory{
    pub fn open(root:&Path,project:Uuid)->Result<Self>{
        ensure!(!project.is_nil(),"invalid snapshot research");
        let root=PrivateRoot::open(root)?;
        let path=root.path.join(CATALOG);read_file(&path)?;
        for suffix in ["-journal","-wal","-shm"]{
            let p=root.path.join(format!("{CATALOG}{suffix}"));
            match fs::symlink_metadata(&p){Ok(_)=>{read_file(&p)?;},Err(e)if e.kind()==std::io::ErrorKind::NotFound=>{},Err(e)=>return Err(e.into())}
        }
        let db=Connection::open_with_flags(&path,OpenFlags::SQLITE_OPEN_READ_ONLY|OpenFlags::SQLITE_OPEN_NO_MUTEX)?;
        db.execute_batch("PRAGMA query_only=ON; PRAGMA trusted_schema=OFF;")?;
        db.busy_timeout(std::time::Duration::from_millis(75))?;
        let (n,bound):(i64,String)=db.query_row("SELECT count(*), min(project) FROM binding",[],|r|Ok((r.get(0)?,r.get(1)?)))?;
        ensure!(n==1&&bound==project.to_string(),"snapshot catalog belongs to another research");
        root.verify()?;
        Ok(Self{root,db,project})
    }
    pub fn version(&self,id:Uuid)->Result<SnapshotVersion>{self.root.verify()?;catalog_version(&self.db,self.project,id)}
    pub fn recent(&self,limit:usize)->Result<Vec<SnapshotSummary>>{self.root.verify()?;catalog_recent(&self.db,self.project,limit)}
    pub fn restore_operations(&self)->Result<Vec<RestoreOperation>>{self.root.verify()?;catalog_restore_operations(&self.db)}
}
pub fn prepare_snapshot_catalog(root:&Path,lease:&WorkspaceLease)->Result<()>{
    if fs::symlink_metadata(root).is_err_and(|e|e.kind()==std::io::ErrorKind::NotFound){
        check_ancestors(root.parent().context("snapshot parent unavailable")?)?;
        lease.check_snapshot_storage(root)?;
        secure_dir_create(root)?;
    }
    lease.check_snapshot_storage(root)?;PrivateRoot::open(root)?.verify()
}
pub fn open_native_backend(root:&Path,lease:&WorkspaceLease)->Result<NativeSnapshotBackend>{
    prepare_snapshot_catalog(root,lease)?;
    let root_guard=PrivateRoot::open(root)?;
    let payload=root.join("native");
    if fs::symlink_metadata(&payload).is_err_and(|e|e.kind()==std::io::ErrorKind::NotFound){secure_dir_create(&payload)?;}
    root_guard.verify()?;lease.check_snapshot_storage(&payload)?;
    NativeSnapshotBackend::open(&payload)
}
impl SnapshotStore<NativeSnapshotBackend>{
    pub fn open_native(root:&Path,lease:&WorkspaceLease)->Result<Self>{
        Self::open(root,lease,open_native_backend(root,lease)?)
    }
}
impl<B:SnapshotBackend> SnapshotStore<B>{
    pub fn open(root:&Path,lease:&WorkspaceLease,backend:B)->Result<Self>{
        lease.check_snapshot_storage(root)?;
        if let Some(path)=backend.private_storage_path(){lease.check_snapshot_storage(path)?;}
        let root=PrivateRoot::open(root)?;
        let lock_path=root.path.join(LOCK);
        let lock=if fs::symlink_metadata(&lock_path).is_err_and(|e|e.kind()==std::io::ErrorKind::NotFound){create_file(&lock_path)?}else{
            read_file(&lock_path)?;OpenOptions::new().read(true).write(true).open(&lock_path)?
        };
        lock.try_lock().context("snapshot catalog already open")?;
        let db_path=root.path.join(CATALOG);
        if fs::symlink_metadata(&db_path).is_err_and(|e|e.kind()==std::io::ErrorKind::NotFound){create_file(&db_path)?;}
        read_file(&db_path)?;
        for suffix in ["-journal","-wal","-shm"]{
            let p=root.path.join(format!("{CATALOG}{suffix}"));
            if fs::symlink_metadata(&p).is_ok(){read_file(&p)?;}
        }
        let db=Connection::open(&db_path)?;
        db.execute_batch("PRAGMA journal_mode=DELETE; PRAGMA synchronous=FULL; PRAGMA foreign_keys=ON;
            CREATE TABLE IF NOT EXISTS binding(project TEXT PRIMARY KEY NOT NULL);
            CREATE TABLE IF NOT EXISTS versions(id TEXT PRIMARY KEY, project TEXT NOT NULL, manifest BLOB NOT NULL, digest TEXT NOT NULL, backend TEXT NOT NULL, handle TEXT NOT NULL, created_ms INTEGER NOT NULL, files INTEGER NOT NULL, directories INTEGER NOT NULL, bytes INTEGER NOT NULL, origin BLOB, known_matcher INTEGER);
            CREATE TABLE IF NOT EXISTS restores(id TEXT PRIMARY KEY, target TEXT NOT NULL, recovery TEXT NOT NULL, state TEXT NOT NULL);")?;
        if !has_version_column(&db,"origin")?{db.execute("ALTER TABLE versions ADD COLUMN origin BLOB",[])?;}
        if !has_version_column(&db,"known_matcher")?{db.execute("ALTER TABLE versions ADD COLUMN known_matcher INTEGER",[])?;}
        let project=lease.project_id();
        db.execute("INSERT INTO binding(project) SELECT ?1 WHERE NOT EXISTS(SELECT 1 FROM binding)",[project.to_string()])?;
        let (n,bound):(i64,String)=db.query_row("SELECT count(*), min(project) FROM binding",[],|r|Ok((r.get(0)?,r.get(1)?)))?;
        ensure!(n==1&&bound==project.to_string(),"snapshot catalog belongs to another research");
        root.verify()?;
        Ok(Self{root,db,_lock:lock,backend,project,identity:Uuid::new_v4(),matcher:None,policy:None,origin:SnapshotOrigin::Manual})
    }
    pub fn set_secret_matcher(&mut self,matcher:Arc<SecretMatcher>){self.matcher=Some(matcher);}
    pub fn set_content_guard(&mut self,policy:Arc<dyn SnapshotContentPolicy>){self.policy=Some(policy);}
    pub fn set_origin(&mut self,origin:SnapshotOrigin){self.origin=origin;}
    fn check(&self,lease:&WorkspaceLease,g:&dyn Fn()->bool)->Result<()>{
        current(g)?;if let Some(p)=&self.policy{p.check_current()?;}
        ensure!(lease.project_id()==self.project,"snapshot research scope changed");
        self.root.verify()?;lease.check_snapshot_storage(&self.root.path)?;
        if let Some(path)=self.backend.private_storage_path(){lease.check_snapshot_storage(path)?;}Ok(())
    }
    fn save(&mut self,lease:&WorkspaceLease,scope:SnapshotScope,g:&dyn Fn()->bool)->Result<SnapshotVersion>{
        self.check(lease,g)?;
        ensure!(match &self.origin{
            SnapshotOrigin::AgentMutation{task_id,..}|SnapshotOrigin::AgentRun{task_id}=>task_id.is_none_or(|id|!id.is_nil()),
            SnapshotOrigin::RestoreSafety{snapshot_id}=>!snapshot_id.is_nil(),SnapshotOrigin::Manual=>true,
        },"invalid snapshot origin");
        let temp=tempfile::Builder::new().prefix(".capture-").tempdir_in(&self.root.path)?;
        let dir=temp.path().join("tree");secure_dir_create(&dir)?;
        let manifest=snapshot_stage(lease,scope,&dir,self.matcher.as_deref(),self.policy.as_deref(),g)?;
        self.check(lease,g)?;
        let digest=manifest_digest(&manifest)?;
        let policy=self.policy.as_ref();
        let guarded=||g()&&policy.is_none_or(|p|p.check_current().is_ok());
        let handle=self.backend.save(&manifest,&dir,&guarded)?;
        ensure!(!handle.is_empty()&&handle.len()<=MAX_HANDLE&&!handle.chars().any(char::is_control),"invalid snapshot pin");
        self.check(lease,g)?;
        let backend=self.backend.backend_id().to_owned();let id=manifest.snapshot_id.to_string();
        let bytes=serde_json::to_vec(&manifest)?;
        let created=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?.as_millis().min(i64::MAX as u128) as i64;
        let (mut files,mut dirs,mut size)=(0i64,0i64,0i64);
        for e in &manifest.entries {match &e.kind{SnapshotEntryKind::File{bytes,..}=>{files+=1;size+=*bytes as i64},SnapshotEntryKind::Directory=>dirs+=1,_=>{}}}
        let origin=serde_json::to_vec(&self.origin)?;
        let known_matcher=self.matcher.is_some()||self.policy.as_ref().is_some_and(|v|v.has_known_matcher());
        self.db.execute("INSERT INTO versions(id,project,manifest,digest,backend,handle,created_ms,files,directories,bytes,origin,known_matcher) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12)",
            params![id,self.project.to_string(),bytes,digest,backend,handle,created,files,dirs,size,origin,known_matcher])?;
        Ok(SnapshotVersion{manifest,manifest_sha256:digest,backend,handle})
    }
    pub fn capture(&mut self,lease:&WorkspaceLease,g:&dyn Fn()->bool)->Result<SnapshotVersion>{self.save(lease,SnapshotScope::EntireWorkspace,g)}
    pub fn capture_paths(&mut self,lease:&WorkspaceLease,paths:&[RelativePath],g:&dyn Fn()->bool)->Result<SnapshotVersion>{
        let selected:BTreeSet<_>=paths.iter().map(|p|p.as_str().to_owned()).collect();
        ensure!(!selected.is_empty()&&selected.len()<=MAX_ENTRIES&&selected.iter().all(|p|snapshot_path_allowed(p)),"invalid snapshot selection");
        self.save(lease,SnapshotScope::Paths(selected.into_iter().collect()),g)
    }
    pub fn version(&self,id:Uuid)->Result<SnapshotVersion>{self.root.verify()?;catalog_version(&self.db,self.project,id)}
    pub fn versions(&self,after:Option<Uuid>,limit:usize)->Result<Vec<Uuid>>{
        self.root.verify()?;ensure!((1..=256).contains(&limit),"invalid snapshot page");
        let mut stmt=self.db.prepare("SELECT id FROM versions WHERE project=?1 AND id>?2 ORDER BY id LIMIT ?3")?;
        let rows=stmt.query_map(params![self.project.to_string(),after.map(|v|v.to_string()).unwrap_or_default(),limit as i64],|r|r.get::<_,String>(0))?;
        rows.map(|r|Ok(Uuid::parse_str(&r?)?)).collect()
    }
    pub fn recent(&self,limit:usize)->Result<Vec<SnapshotSummary>>{self.root.verify()?;catalog_recent(&self.db,self.project,limit)}
    pub fn restore_operations(&self)->Result<Vec<RestoreOperation>>{self.root.verify()?;catalog_restore_operations(&self.db)}
    fn live_with_metadata(&self,lease:&WorkspaceLease,path:&str,g:&dyn Fn()->bool)
        ->Result<(SnapshotEntryKind,Option<SnapshotFileMetadata>)>{
        let (mut found,_)=observe(lease,path,g)?;
        let mut metadata=None;
        if let SnapshotEntryKind::File{bytes,sha256}=&mut found{
            let (r,m)=lease.snapshot_file_stream(&RelativePath::new(path)?,&mut std::io::sink(),g)?;
            ensure!(r.total_bytes==*bytes,"current workspace file changed");*sha256=r.sha256;
            metadata=Some(m);
        }
        Ok((found,metadata))
    }
    fn live(&self,lease:&WorkspaceLease,path:&str,g:&dyn Fn()->bool)->Result<SnapshotEntryKind>{
        Ok(self.live_with_metadata(lease,path,g)?.0)
    }
    fn unchanged_review(&self,lease:&WorkspaceLease,change:&RestoreChange,g:&dyn Fn()->bool)->Result<bool>{
        let (found,metadata)=self.live_with_metadata(lease,&change.path,g)?;
        Ok(found==change.before&&metadata==change.before_metadata)
    }
    pub fn preview_restore(&self,lease:&WorkspaceLease,id:Uuid,paths:&[RelativePath],g:&dyn Fn()->bool)->Result<RestorePreview>{
        self.check(lease,g)?;
        let v=self.version(id)?;ensure!(v.backend==self.backend.backend_id(),"snapshot backend unavailable");
        let map:BTreeMap<_,_>=v.manifest.entries.iter().map(|e|(e.path.as_str(),&e.kind)).collect();
        let mut changes=Vec::new();let mut unsupported=Vec::new();
        let mut selected:BTreeSet<_>=paths.iter().map(|p|p.as_str()).collect();
        ensure!(!selected.is_empty()&&selected.len()<=MAX_ENTRIES,"restore requires exact selected paths");
        // Only recorded descendants of explicitly selected directories.
        // No unrelated or newly-created live file is removed.
        for root in selected.clone(){
            if map.get(root).is_some_and(|k|matches!(k,SnapshotEntryKind::Directory)){
                selected.extend(map.keys().copied().filter(|p|is_below(p,root)));
            }
        }
        for path in selected.clone(){
            let mut p=parent(path);
            while let Some(ancestor)=p{
                if map.get(ancestor).is_some_and(|k|matches!(k,SnapshotEntryKind::Directory)){
                    if self.live(lease,ancestor,g)?==SnapshotEntryKind::Missing{selected.insert(ancestor);}
                }
                p=parent(ancestor);
            }
        }
        ensure!(selected.len()<=MAX_ENTRIES,"restore selection too large");
        for path in selected{
            let after=map.get(path).context("selected path not recorded in snapshot")?;
            let (before,before_metadata)=self.live_with_metadata(lease,path,g)?;
            let after_metadata=v.manifest.file_metadata.get(path).cloned();
            let metadata_matches=after_metadata.as_ref().is_none_or(|m|before_metadata.as_ref().is_some_and(|now|now.matches_desired(m)));
            if &before==*after&&metadata_matches{continue}
            let supported=after_metadata.as_ref().is_none_or(SnapshotFileMetadata::supported_on_current_platform)&&match (&before,*after){
                (SnapshotEntryKind::Missing,SnapshotEntryKind::Directory)=>true,
                (SnapshotEntryKind::Missing,SnapshotEntryKind::File{bytes,..})=>*bytes<=MAX_ARCHIVE_FILE_BYTES,
                (SnapshotEntryKind::File{bytes:a,..},SnapshotEntryKind::File{bytes:b,..})=>*a<=MAX_ARCHIVE_FILE_BYTES&&*b<=MAX_ARCHIVE_FILE_BYTES,
                (SnapshotEntryKind::File{bytes,..},SnapshotEntryKind::Missing)=>*bytes<=MAX_ARCHIVE_FILE_BYTES,
                (SnapshotEntryKind::Missing,SnapshotEntryKind::DependencyLink{link})=>{
                    if !cfg!(target_os="linux")||link.issue.is_some(){false}
                    else if let Some(target)=&link.target_path{
                        let current=self.live(lease,target,g)?;
                        matches!(current,SnapshotEntryKind::Directory|SnapshotEntryKind::File{..})||
                            (current==SnapshotEntryKind::Missing&&map.get(target.as_str()).is_some_and(|k|
                                matches!(k,SnapshotEntryKind::Directory|SnapshotEntryKind::File{..}))&&
                                paths.iter().any(|p|is_below(target,p.as_str())))
                    }else{false}
                },
                _=>false,
            };
            if !supported{unsupported.push(path.to_owned());}
            changes.push(RestoreChange{path:path.into(),before,after:(*after).clone(),before_metadata,after_metadata});
        }
        changes.sort_by_key(|c|matches!(&c.after,SnapshotEntryKind::DependencyLink{..}));
        Ok(RestorePreview{store:self.identity,project:self.project,snapshot:id,current:changes,unsupported})
    }
    /// Preserve a fresh, independently verified pre-restore snapshot before
    /// applying any mutation. On interruption that snapshot and the unfinished
    /// operation remain available; never silently retry or overwrite data.
    pub fn apply_restore(&mut self,lease:&WorkspaceLease,preview:RestorePreview,approved:bool,g:&dyn Fn()->bool)->Result<RestoreReceipt>{
        ensure!(approved&&preview.store==self.identity&&preview.project==self.project,"exact owner snapshot restore approval required");
        self.check(lease,g)?;
        ensure!(preview.unsupported.is_empty()&&!preview.current.is_empty(),"restore contains unsupported or no changes");
        ensure!(lease.rights().write&&lease.rights().delete,"restore requires reviewed write/delete authority");
        let v=self.version(preview.snapshot)?;
        let temp=tempfile::Builder::new().prefix(".restore-").tempdir_in(&self.root.path)?;
        let stage=temp.path().join("tree");
        let policy=self.policy.as_ref();
        let guarded=||g()&&policy.is_none_or(|p|p.check_current().is_ok());
        self.backend.materialize(&v,&stage,&guarded)?;
        verify_materialized_tree(&v.manifest,&stage,g)?;
        for c in &preview.current{
            if let SnapshotEntryKind::File{bytes,sha256}=&c.after{
                let filter=FilteredWriter{dest:std::io::sink(),matcher:self.matcher.as_deref(),policy:self.policy.as_deref(),tail:Zeroizing::new(Vec::new())};
                let (n,sha)=hash_copy(read_file(&stage.join(&c.path))?,filter,*bytes,g)?;
                ensure!(n==*bytes&&sha==*sha256,"snapshot materialized content changed");
            }
        }
        self.check(lease,g)?;
        let paths:Vec<_>=preview.current.iter().map(|c|RelativePath::new(&c.path)).collect::<Result<_>>()?;
        // Verify every current value before storing recovery, and prove the
        // captured recovery state matches exactly what owner reviewed.
        for c in &preview.current{ensure!(self.unchanged_review(lease,c,g)?,"workspace changed after restore preview")}
        let original_origin=std::mem::replace(&mut self.origin,SnapshotOrigin::RestoreSafety{snapshot_id:preview.snapshot});
        let recovery=self.capture_paths(lease,&paths,g);
        self.origin=original_origin;
        let recovery=recovery?;
        let recover:BTreeMap<_,_>=recovery.manifest.entries.iter().map(|e|(e.path.as_str(),&e.kind)).collect();
        for c in &preview.current{ensure!(recover.get(c.path.as_str())==Some(&&c.before)
            &&recovery.manifest.file_metadata.get(&c.path)==c.before_metadata.as_ref(),"pre-restore snapshot bytes or metadata changed");}
        let op=Uuid::new_v4();
        self.db.execute("INSERT INTO restores(id,target,recovery,state) VALUES(?1,?2,?3,'pending')",
            params![op.to_string(),v.manifest.snapshot_id.to_string(),recovery.manifest.snapshot_id.to_string()])?;
        let mut changed=Vec::new();
        for c in &preview.current{
            self.check(lease,g)?;
            ensure!(self.unchanged_review(lease,c,g)?,"workspace changed during restore");
            let p=RelativePath::new(&c.path)?;
            let guarded=||g()&&self.policy.as_ref().is_none_or(|p|p.check_current().is_ok());
            match (&c.before,&c.after){
                (SnapshotEntryKind::Missing,SnapshotEntryKind::Directory)=>{
                    let r=lease.review_create_dir(&p)?;lease.apply_create_dir_guarded(r,true,&guarded)?;
                }
                (SnapshotEntryKind::File{sha256,..},SnapshotEntryKind::Missing)=>{
                    lease.apply_snapshot_file(&p,WriteExpectation::Sha256(sha256.clone()),c.before_metadata.as_ref(),None,&guarded)?;
                }
                (SnapshotEntryKind::Missing,SnapshotEntryKind::DependencyLink{link})=>lease.restore_snapshot_link(link,&guarded)?,
                (before,SnapshotEntryKind::File{bytes,sha256})=>{
                    let mut f=read_file(&stage.join(&c.path))?;
                    let expected=match before{SnapshotEntryKind::Missing=>WriteExpectation::Missing,
                        SnapshotEntryKind::File{sha256,..}=>WriteExpectation::Sha256(sha256.clone()),_=>bail!("unsupported restore kind")};
                    lease.apply_snapshot_file(&p,expected,c.before_metadata.as_ref(),
                        Some(SnapshotFileSource{reader:&mut f,bytes:*bytes,sha256,metadata:c.after_metadata.as_ref()}),&guarded)?;
                }
                _=>bail!("unsupported restore kind")
            }
            changed.push(c.path.clone());
        }
        self.check(lease,g)?;
        self.db.execute("UPDATE restores SET state='complete' WHERE id=?1 AND state='pending'",[op.to_string()])?;
        Ok(RestoreReceipt{operation_id:op,restored_snapshot:v.manifest.snapshot_id,recovery_snapshot:recovery.manifest.snapshot_id,changed_paths:changed})
    }
}

#[cfg(all(test,target_os="linux"))]
mod tests{
    use super::*;
    use crate::study_workspace::{WorkspaceRootReview,WorkspaceRights};
    use std::os::unix::fs::{DirBuilderExt,symlink};
    struct Fixture{_temp:tempfile::TempDir,workspace:PathBuf,root:PathBuf,lease:WorkspaceLease}
    fn fixture()->Result<Fixture>{
        let temp=tempfile::tempdir_in(std::env::current_dir()?)?;
        let workspace=temp.path().join("workspace");let lib=temp.path().join("library");
        for p in [&workspace,&lib]{fs::DirBuilder::new().mode(0o700).create(p)?;}
        let root=temp.path().join("snapshots");
        let lease=WorkspaceRootReview::new(Uuid::new_v4(),&workspace,&lib)?.approve(true,WorkspaceRights::ALL)?;
        Ok(Fixture{_temp:temp,workspace,root,lease})
    }
    fn p(s:&str)->RelativePath{RelativePath::new(s).unwrap()}
    #[test]
    fn real_scoped_capture_rollback_preserves_current_and_prior_versions()->Result<()>{
        let f=fixture()?;
        fs::create_dir(f.workspace.join("data"))?;fs::write(f.workspace.join("data/a"),b"original")?;
        fs::write(f.workspace.join("data/b"),b"unrelated")?;fs::create_dir(f.workspace.join("tmp"))?;
        fs::write(f.workspace.join("tmp/cache"),b"temporary")?;
        // An unrelated unsafe sibling must not block a precise checkpoint.
        symlink("/not-an-authorized-root",f.workspace.join("unrelated-link"))?;
        let mut store=SnapshotStore::open_native(&f.root,&f.lease)?;
        let initial=store.capture_paths(&f.lease,&[p("data/a"),p("data/new")],&||true)?;
        assert_eq!(initial.manifest.entries.len(),3);
        assert_eq!(initial.manifest.entries[2].kind,SnapshotEntryKind::Missing);
        fs::write(f.workspace.join("data/a"),b"modified")?;fs::write(f.workspace.join("data/new"),b"created")?;
        let stale=store.preview_restore(&f.lease,initial.manifest.snapshot_id,&[p("data/a")],&||true)?;
        fs::write(f.workspace.join("data/a"),b"changed again")?;
        assert!(store.apply_restore(&f.lease,stale,true,&||true).is_err());
        assert_eq!(fs::read(f.workspace.join("data/a"))?,b"changed again");
        let preview=store.preview_restore(&f.lease,initial.manifest.snapshot_id,&[p("data/a"),p("data/new")],&||true)?;
        assert_eq!(preview.changes().len(),2);assert!(preview.unsupported().is_empty());
        let receipt=store.apply_restore(&f.lease,preview,true,&||true)?;
        assert_eq!(fs::read(f.workspace.join("data/a"))?,b"original");
        assert!(!f.workspace.join("data/new").exists());assert_eq!(fs::read(f.workspace.join("data/b"))?,b"unrelated");
        assert_eq!(fs::read(f.workspace.join("tmp/cache"))?,b"temporary");
        let recovered=store.version(receipt.recovery_snapshot)?;
        assert_eq!(recovered.manifest.entries.len(),3);
        assert_eq!(store.restore_operations()?[0].state,"complete");
        drop(store);
        let mut reopened=SnapshotStore::open_native(&f.root,&f.lease)?;
        assert!(reopened.recent(10)?.len()>=2);
        let recovery=reopened.preview_restore(&f.lease,receipt.recovery_snapshot,&[p("data/a"),p("data/new")],&||true)?;
        reopened.apply_restore(&f.lease,recovery,true,&||true)?;
        assert_eq!(fs::read(f.workspace.join("data/a"))?,b"changed again");
        assert_eq!(fs::read(f.workspace.join("data/new"))?,b"created");Ok(())
    }
    #[test]
    fn full_capture_dependency_dirs_internal_link_and_sensitive_omissions()->Result<()>{
        let f=fixture()?;
        for path in ["node_modules","node_modules/.bin",".venv","arbitrary","tmp"]{fs::create_dir(f.workspace.join(path))?;}
        fs::write(f.workspace.join("node_modules/tool"),b"tool")?;
        fs::write(f.workspace.join(".venv/py"),b"environment")?;
        symlink("../tool",f.workspace.join("node_modules/.bin/tool"))?;
        symlink("/nonexistent",f.workspace.join(".venv/outside"))?;
        fs::write(f.workspace.join("tmp/scratch"),b"tmp")?;
        fs::write(f.workspace.join(".env"),b"synthetic confidential file")?;
        let mut store=SnapshotStore::open_native(&f.root,&f.lease)?;
        let v=store.capture(&f.lease,&||true)?;
        assert!(v.manifest.entries.iter().any(|e|e.path==".venv/py"));
        assert!(v.manifest.entries.iter().any(|e|e.path=="arbitrary"));
        assert!(!v.manifest.entries.iter().any(|e|e.path==".env"||e.path.starts_with("tmp")));
        let link=v.manifest.entries.iter().find(|e|e.path=="node_modules/.bin/tool").unwrap();
        assert!(matches!(&link.kind,SnapshotEntryKind::DependencyLink{link} if link.target_path.as_deref()==Some("node_modules/tool")));
        let outside=v.manifest.entries.iter().find(|e|e.path==".venv/outside").unwrap();
        assert!(matches!(&outside.kind,SnapshotEntryKind::DependencyLink{link} if link.target_path.is_none()));
        fs::remove_file(f.workspace.join("node_modules/.bin/tool"))?;
        let preview=store.preview_restore(&f.lease,v.manifest.snapshot_id,&[p("node_modules/.bin/tool")],&||true)?;
        assert!(preview.unsupported().is_empty());store.apply_restore(&f.lease,preview,true,&||true)?;
        assert_eq!(fs::read_link(f.workspace.join("node_modules/.bin/tool"))?,PathBuf::from("../tool"));
        assert!(SnapshotStore::open_native(&f.workspace.join("snapshots"),&f.lease).is_err());
        assert!(!f.workspace.join("snapshots").exists());
        assert!(store.capture_paths(&f.lease,&[p("tmp/scratch")],&||true).is_err());
        f.lease.revoke();assert!(store.capture(&f.lease,&||true).is_err());Ok(())
    }
    #[test]
    fn immutable_payload_damage_and_unapproved_restore_refused()->Result<()>{
        let f=fixture()?;fs::write(f.workspace.join("a"),b"first")?;
        let mut store=SnapshotStore::open_native(&f.root,&f.lease)?;
        let v=store.capture_paths(&f.lease,&[p("a")],&||true)?;
        fs::write(f.workspace.join("a"),b"second")?;
        let preview=store.preview_restore(&f.lease,v.manifest.snapshot_id,&[p("a")],&||true)?;
        assert!(store.apply_restore(&f.lease,preview,false,&||true).is_err());
        fs::write(f.root.join("native").join(&v.handle).join("a"),b"wrong")?;
        let preview=store.preview_restore(&f.lease,v.manifest.snapshot_id,&[p("a")],&||true)?;
        assert!(store.apply_restore(&f.lease,preview,true,&||true).is_err());
        assert_eq!(fs::read(f.workspace.join("a"))?,b"second");
        assert_eq!(store.recent(10)?.len(),1);
        Ok(())
    }
    #[test]
    fn stream_owner_restore_large_file_preserves_recovery_and_agent_limits()->Result<()>{
        let f=fixture()?;let path=f.workspace.join("large.bin");
        fn fill(path:&Path,len:u64,byte:u8)->Result<String>{
            let mut file=File::create(path)?;let chunk=[byte;64*1024];let mut remaining=len;let mut hash=Sha256::new();
            while remaining>0{let n=remaining.min(chunk.len() as u64) as usize;file.write_all(&chunk[..n])?;hash.update(&chunk[..n]);remaining-=n as u64;}
            file.sync_all()?;Ok(format!("{:x}",hash.finalize()))
        }
        let original_size=18*1024*1024+11;let old_hash=fill(&path,original_size,0x31)?;
        let mut store=SnapshotStore::open_native(&f.root,&f.lease)?;
        let task=Uuid::new_v4();store.set_origin(SnapshotOrigin::AgentRun{task_id:Some(task)});
        let v=store.capture_paths(&f.lease,&[p("large.bin")],&||true)?;
        let reader=SnapshotHistory::open(&f.root,f.lease.project_id())?;
        let summary=reader.recent(10)?;assert_eq!(summary[0].origin,Some(SnapshotOrigin::AgentRun{task_id:Some(task)}));
        assert_eq!(summary[0].known_matcher,Some(false));
        assert!(SnapshotHistory::open(&f.root,Uuid::new_v4()).is_err());
        let new_size=64*1024*1024+1;let new_hash=fill(&path,new_size,0x32)?;
        // Ordinary Agent read remains limited; owner capture/rollback is separate.
        assert!(f.lease.read(&p("large.bin"),0,1).is_err());
        let review=store.preview_restore(&f.lease,v.manifest.snapshot_id,&[p("large.bin")],&||true)?;
        assert!(review.unsupported().is_empty());
        let receipt=store.apply_restore(&f.lease,review,true,&||true)?;
        let fetched=f.lease.archive_stream(&p("large.bin"),&mut std::io::sink(),&||true)?;
        assert_eq!(fetched.total_bytes,original_size);assert_eq!(fetched.sha256,old_hash);
        let review=store.preview_restore(&f.lease,receipt.recovery_snapshot,&[p("large.bin")],&||true)?;
        assert!(review.unsupported().is_empty());store.apply_restore(&f.lease,review,true,&||true)?;
        let fetched=f.lease.archive_stream(&p("large.bin"),&mut std::io::sink(),&||true)?;
        assert_eq!(fetched.total_bytes,new_size);assert_eq!(fetched.sha256,new_hash);
        assert!(reader.restore_operations()?.iter().all(|o|o.state=="complete"));
        Ok(())
    }
    #[test]
    fn stale_content_policy_refuses_publication_and_restore()->Result<()>{
        use std::sync::atomic::{AtomicBool,Ordering};
        struct Policy(AtomicBool);
        impl SnapshotContentPolicy for Policy{
            fn check_current(&self)->Result<()>{ensure!(self.0.load(Ordering::Acquire),"stale");Ok(())}
            fn check_chunk(&self,bytes:&[u8])->Result<()>{ensure!(!bytes.windows(4).any(|s|s==b"STOP"),"blocked");Ok(())}
            fn overlap_bytes(&self)->usize{4}
            fn has_known_matcher(&self)->bool{true}
        }
        let f=fixture()?;
        fs::write(f.workspace.join("a"),b"STOP was previously allowed")?;
        let mut store=SnapshotStore::open_native(&f.root,&f.lease)?;
        let v=store.capture_paths(&f.lease,&[p("a")],&||true)?;
        let policy=Arc::new(Policy(AtomicBool::new(true)));
        store.set_content_guard(policy.clone());
        fs::write(f.workspace.join("a"),b"new safe")?;
        let review=store.preview_restore(&f.lease,v.manifest.snapshot_id,&[p("a")],&||true)?;
        assert!(store.apply_restore(&f.lease,review,true,&||true).is_err());
        assert_eq!(fs::read(f.workspace.join("a"))?,b"new safe");
        assert!(store.restore_operations()?.is_empty());
        let v=store.capture_paths(&f.lease,&[p("a")],&||true)?;
        assert_eq!(store.recent(10)?.into_iter().find(|s|s.snapshot_id==v.manifest.snapshot_id).unwrap().known_matcher,Some(true));
        policy.0.store(false,Ordering::Release);
        assert!(store.capture_paths(&f.lease,&[p("a")],&||true).is_err());
        Ok(())
    }

    #[test]
    fn executable_and_mtime_roundtrip_using_pinned_snapshot_and_metadata_only_change()->Result<()>{
        use std::os::unix::fs::{PermissionsExt,MetadataExt};
        let f=fixture()?;fs::create_dir(f.workspace.join("node_modules"))?;
        let path=f.workspace.join("node_modules/tool");
        fs::write(&path,b"#!/bin/sh\nprintf litshop-snapshot-fixture\n")?;
        fs::set_permissions(&path,fs::Permissions::from_mode(0o755))?;
        let time=std::time::UNIX_EPOCH+std::time::Duration::new(1_700_000_003,123_456_789);
        File::open(&path)?.set_modified(time)?;
        let mut store=SnapshotStore::open_native(&f.root,&f.lease)?;
        let v=store.capture_paths(&f.lease,&[p("node_modules/tool")],&||true)?;
        let metadata=v.manifest.file_metadata.get("node_modules/tool").unwrap();
        assert_eq!(metadata.unix_mode,Some(0o755));
        assert_eq!(metadata.modified_unix_seconds,1_700_000_003);
        assert_eq!(metadata.modified_nanoseconds,123_456_789);
        // Immutable native payload remains private, not executable.
        assert_eq!(fs::metadata(f.root.join("native").join(&v.handle).join("node_modules/tool"))?.mode()&0o777,0o600);
        fs::remove_file(&path)?;
        let review=store.preview_restore(&f.lease,v.manifest.snapshot_id,&[p("node_modules/tool")],&||true)?;
        store.apply_restore(&f.lease,review,true,&||true)?;
        let m=fs::metadata(&path)?;assert_eq!(m.mode()&0o777,0o755);
        assert_eq!((m.mtime(),m.mtime_nsec()),(1_700_000_003,123_456_789));
        let output=std::process::Command::new(&path).output()?;
        assert!(output.status.success());assert_eq!(output.stdout,b"litshop-snapshot-fixture");
        // Same bytes, different metadata must still appear in restore preview.
        fs::set_permissions(&path,fs::Permissions::from_mode(0o600))?;
        let review=store.preview_restore(&f.lease,v.manifest.snapshot_id,&[p("node_modules/tool")],&||true)?;
        assert_eq!(review.changes().len(),1);
        assert_eq!(review.changes()[0].before,review.changes()[0].after);
        assert_eq!(review.changes()[0].before_metadata.as_ref().unwrap().unix_mode,Some(0o600));
        // Concurrent chmod must invalidate the exact owner approval, even
        // when its bytes have not changed.
        fs::set_permissions(&path,fs::Permissions::from_mode(0o700))?;
        assert!(store.apply_restore(&f.lease,review,true,&||true).is_err());
        assert_eq!(fs::metadata(&path)?.mode()&0o777,0o700);
        let review=store.preview_restore(&f.lease,v.manifest.snapshot_id,&[p("node_modules/tool")],&||true)?;
        store.apply_restore(&f.lease,review,true,&||true)?;
        assert_eq!(fs::metadata(&path)?.mode()&0o777,0o755);
        // Privileged mode cannot be inserted into a trusted manifest or
        // snapshotted as a future executable privilege.
        let mut invalid=v.manifest.clone();
        invalid.file_metadata.get_mut("node_modules/tool").unwrap().unix_mode=Some(0o4755);
        assert!(validate_manifest(&invalid).is_err());
        fs::set_permissions(&path,fs::Permissions::from_mode(0o4755))?;
        assert!(store.capture_paths(&f.lease,&[p("node_modules/tool")],&||true).is_err());
        Ok(())
    }
    #[test]
    fn old_manifest_without_metadata_retains_its_exact_digest()->Result<()>{
        let m=SnapshotManifest{project_id:Uuid::new_v4(),snapshot_id:Uuid::new_v4(),
            scope:SnapshotScope::Paths(vec!["a".into()]),entries:vec![SnapshotEntry{path:"a".into(),kind:SnapshotEntryKind::Missing}],file_metadata:BTreeMap::new()};
        let data=serde_json::to_vec(&m)?;
        assert!(!String::from_utf8_lossy(&data).contains("file_metadata"));
        let reopened:SnapshotManifest=serde_json::from_slice(&data)?;
        assert!(reopened.file_metadata.is_empty());assert_eq!(manifest_digest(&reopened)?,format!("{:x}",Sha256::digest(data)));
        Ok(())
    }

}
