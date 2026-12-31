//! Host-only metadata discovery for Node and C++ toolchains. A discovered
//! locator is never an execution authorization. No project binary is probed,
//! PATH from a model/tool is never consumed, and no network lookup is made.
//! Automatic probes are shared by all study actors for one minute.
use serde_json::{json,Value};
use sha2::{Digest,Sha256};
use std::{collections::BTreeSet,path::{Path,PathBuf},sync::{Mutex,OnceLock},time::{Duration,Instant}};

#[cfg(unix)]
#[path="toolchain_awareness/unix.rs"]
mod platform;
#[cfg(windows)]
#[path="toolchain_awareness/windows.rs"]
mod platform;

const TTL:Duration=Duration::from_secs(60);
const MAX_REGISTERED:usize=8;

#[derive(Debug,Clone,Copy,PartialEq,Eq,PartialOrd,Ord)]
pub enum ToolchainKind{Node,GnuCpp,ClangCpp,MsvcCpp}
impl ToolchainKind{
    const ALL:[Self;4]=[Self::Node,Self::GnuCpp,Self::ClangCpp,Self::MsvcCpp];
    fn label(self)->&'static str{match self{
        Self::Node=>"node",Self::GnuCpp=>"g++",Self::ClangCpp=>"clang++",Self::MsvcCpp=>"cl",
    }}
    fn matches_name(self,name:&str)->bool{
        let name=name.to_ascii_lowercase();
        let name=name.strip_suffix(".exe").unwrap_or(&name);
        match self{
            Self::Node=>matches!(name,"node"|"nodejs"),
            Self::GnuCpp=>name=="g++"||name.strip_prefix("g++-").is_some_and(version_component),
            Self::ClangCpp=>name=="clang++"||name.strip_prefix("clang++-").is_some_and(version_component),
            Self::MsvcCpp=>name=="cl",
        }
    }
}
fn version_component(s:&str)->bool{!s.is_empty()&&s.len()<=16&&s.bytes().all(|b|b.is_ascii_digit()||b==b'.')}

#[derive(Debug,Clone,PartialEq,Eq)]
struct Version{value:String,source:&'static str}
#[derive(Debug,Clone,PartialEq,Eq)]
struct Entry{
    kind:ToolchainKind,
    path:PathBuf,
    /// The system entry passed platform trust checks. Owner-registered paths
    /// are metadata only and intentionally never executed on discovery.
    system:bool,
    display:String,
    version:Option<Version>,
}
impl Entry{
    fn locator(&self)->String{
        let mut h=Sha256::new();h.update(b"litshop-toolchain-locator-v1\0");
        h.update(self.kind.label().as_bytes());h.update(self.path.as_os_str().as_encoded_bytes());
        let digest=format!("{:x}",h.finalize());
        format!("toolchain:{}:{}",self.kind.label(),&digest[..24])
    }
}

/// Explicitly registered by a host owner, never deserialized from Agent
/// arguments. Metadata validation is repeated at observation; registration
/// does not run programs or grant filesystem/execute access.
#[derive(Debug,Clone)]
pub struct RegisteredToolchain{kind:ToolchainKind,path:PathBuf}
impl RegisteredToolchain{
    pub fn new(kind:ToolchainKind,path:PathBuf)->anyhow::Result<Self>{
        anyhow::ensure!(path.is_absolute()&&path.file_name().and_then(|n|n.to_str()).is_some_and(|n|kind.matches_name(n)),
            "registered toolchain requires an absolute path and recognized executable name");
        Ok(Self{kind,path})
    }
}
#[derive(Debug,Clone,Default)]
pub struct ToolchainSnapshot{entries:Vec<Entry>}
impl ToolchainSnapshot{
    /// Bounded stable model-visible values. No raw home paths, raw probe
    /// stdout, environment variables, project path, or device user name.
    pub fn projection(&self)->Value{
        let mut rows=Vec::new();
        for kind in ToolchainKind::ALL{
            if let Some(e)=self.entries.iter().find(|e|e.kind==kind){
                rows.push(json!({"kind":kind.label(),"state":"located","path":e.display,
                    "locator":e.locator(),"version":e.version.as_ref().map(|v|v.value.as_str()),
                    "version_source":e.version.as_ref().map(|v|v.source),
                    "origin":if e.system{"system"}else{"owner_registered"}}));
            }else{
                rows.push(json!({"kind":kind.label(),"state":"not_detected"}));
            }
        }
        json!({"source":"toolchains","platform":std::env::consts::OS,"items":rows})
    }
    /// Host-only locator resolution for a later separately authorized action.
    /// Rechecks the exact path and qualification; not a runnable command.
    pub fn host_path(&self,locator:&str)->Option<PathBuf>{
        let e=self.entries.iter().find(|e|e.locator()==locator)?;
        if e.system{
            #[cfg(any(unix,windows))]
            {return platform::validate_system(&e.path).filter(|p|p==&e.path)}
            #[cfg(not(any(unix,windows)))]
            {return None}
        }
        registered_file(&e.path).filter(|p|p==&e.path)
    }
}

fn clean_relative(p:&Path)->Option<String>{
    let pieces=p.components().map(|c|match c{
        std::path::Component::Normal(s)=>s.to_str(),
        _=>None,
    }).collect::<Option<Vec<_>>>()?;
    if pieces.is_empty()||pieces.iter().any(|s|s.is_empty()||s.chars().any(char::is_control)){return None}
    let joined=pieces.join("/");
    (joined.len()<=240).then_some(joined)
}
fn display_path(kind:ToolchainKind,path:&Path,system:bool)->String{
    // An owner path stays recognizable without exposing a user name or drive
    // prefix. The stable opaque locator separately resolves the exact host path.
    let home_key=if cfg!(windows){"USERPROFILE"}else{"HOME"};
    if let Some(home)=std::env::var_os(home_key).map(PathBuf::from).filter(|p|p.is_absolute()){
        let canonical=home.canonicalize().unwrap_or(home);
        if let Ok(rel)=path.strip_prefix(&canonical){
            if let Some(relative)=clean_relative(rel){
                return format!("{}/{}",if cfg!(windows){"%USERPROFILE%"}else{"$HOME"},relative);
            }
        }
    }
    if system{
        #[cfg(unix)]
        if let Some(relative)=path.strip_prefix("/").ok().and_then(clean_relative){
            return format!("$SYSTEM/{relative}")
        }
        #[cfg(windows)]
        if let Some(relative)=platform::display_system(path){return relative}
        return format!("$SYSTEM/{}",kind.label())
    }
    format!("$REGISTERED/{}",kind.label())
}
impl Entry{
    fn new(kind:ToolchainKind,path:PathBuf,system:bool,version:Option<Version>)->Self{
        let display=display_path(kind,&path,system);
        Self{kind,path,system,display,version}
    }
}

fn registered_file(path:&Path)->Option<PathBuf>{
    let m=std::fs::symlink_metadata(path).ok()?;
    if !m.is_file()||m.file_type().is_symlink(){return None}
    #[cfg(windows)]{
        use std::os::windows::fs::MetadataExt;
        if m.file_attributes()&0x400!=0{return None}
    }
    #[cfg(unix)]{
        use std::os::unix::fs::PermissionsExt;
        if m.permissions().mode()&0o111==0{return None}
    }
    let path=path.canonicalize().ok()?;
    Some(path)
}

type Cache=Option<(Instant,Vec<Entry>)>;
static CACHE:OnceLock<Mutex<Cache>>=OnceLock::new();
fn system_entries()->Vec<Entry>{
    let mut cache=CACHE.get_or_init(Default::default).lock().unwrap_or_else(|e|e.into_inner());
    if let Some((time,entries))=cache.as_ref(){
        if time.elapsed()<TTL{return entries.clone()}
    }
    #[cfg(any(unix,windows))]
    let entries=platform::discover();
    #[cfg(not(any(unix,windows)))]
    let entries=Vec::new();
    *cache=Some((Instant::now(),entries.clone()));
    entries
}
/// Stable snapshot of actual system toolchain locations and best available
/// verified version metadata. Call from the host's background env worker.
pub fn observe_toolchains(workspace:Option<&Path>)->ToolchainSnapshot{
    observe_toolchains_with_registered(workspace,&[])
}
pub fn observe_toolchains_with_registered(workspace:Option<&Path>,registered:&[RegisteredToolchain])->ToolchainSnapshot{
    let canonical_workspace=workspace.and_then(|p|p.canonicalize().ok());
    let outside=|p:&Path|!workspace.is_some_and(|w|p.starts_with(w))
        && !canonical_workspace.as_ref().is_some_and(|w|p.starts_with(w));
    let mut entries=Vec::new();
    let mut seen=BTreeSet::new();
    // Explicit host registrations take precedence but are metadata-only:
    // their version is unknown, and a workspace cannot shadow the discovery.
    for registered in registered.iter().take(MAX_REGISTERED){
        if !outside(&registered.path){continue}
        let Some(path)=registered_file(&registered.path).filter(|p|outside(p))else{continue};
        if seen.insert(registered.kind){entries.push(Entry::new(registered.kind,path,false,None));}
    }
    for entry in system_entries(){
        if outside(&entry.path)&&seen.insert(entry.kind){entries.push(entry);}
    }
    entries.sort_by_key(|e|e.kind);
    ToolchainSnapshot{entries}
}

#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn toolchain_observation_is_bounded_stable_and_not_a_grant(){
        let first=observe_toolchains(None);
        let second=observe_toolchains(None);
        assert_eq!(first.projection(),second.projection());
        let data=first.projection();
        assert_eq!(data["source"],"toolchains");
        assert_eq!(data["items"].as_array().unwrap().len(),4);
        assert!(serde_json::to_vec(&data).unwrap().len()<3072);
        for row in data["items"].as_array().unwrap(){
            if let Some(locator)=row["locator"].as_str(){assert!(first.host_path(locator).is_some());}
        }
    }
    #[cfg(unix)]
    #[test]
    fn workspace_shadow_is_rejected_and_registered_binary_is_not_run(){
        use std::os::unix::fs::PermissionsExt;
        let temp=tempfile::tempdir().unwrap();
        let workspace=temp.path().join("project");
        let elsewhere=temp.path().join("registered");
        std::fs::create_dir(&workspace).unwrap();std::fs::create_dir(&elsewhere).unwrap();
        let marker=temp.path().join("executed");
        let executable=|dir:&Path|{
            let path=dir.join("node");
            std::fs::write(&path,format!("#!/bin/sh\ntouch '{}'\n",marker.display())).unwrap();
            std::fs::set_permissions(&path,std::fs::Permissions::from_mode(0o700)).unwrap();path
        };
        let shadow=RegisteredToolchain::new(ToolchainKind::Node,executable(&workspace)).unwrap();
        let explicit=RegisteredToolchain::new(ToolchainKind::Node,executable(&elsewhere)).unwrap();
        let data=observe_toolchains_with_registered(Some(&workspace),&[shadow,explicit]).projection();
        let node=data["items"].as_array().unwrap().iter().find(|r|r["kind"]=="node").unwrap();
        assert_eq!(node["origin"],"owner_registered");assert!(node["version"].is_null());
        assert_eq!(node["path"],"$REGISTERED/node");assert!(!marker.exists());
        assert!(!data.to_string().contains(temp.path().to_string_lossy().as_ref()));
    }
}
