//! Host-only, bounded Python/Conda metadata. No interpreter, shell hook,
//! conda command, project script, credential file or package payload is run
//! or imported. Device roots are explicitly registered outside the workspace.
use anyhow::{ensure,Context,Result};
use serde::{Serialize,Deserialize};
use std::{collections::BTreeSet,path::{Path,PathBuf,Component},sync::{Mutex,OnceLock},time::{Instant,Duration}};
#[cfg(any(target_os="linux",target_os="macos"))]
#[path="python_environment/unix.rs"]
mod unix;
#[cfg(any(target_os="linux",target_os="macos"))]
use unix::Dir;
#[cfg(windows)]
use crate::study_workspace::EnvironmentMetadataDir as Dir;

const MAX_ROOTS:usize=16;
const MAX_ENVS:usize=20;
const MAX_DIR_SCAN:usize=8192;
const MAX_CONFIG:usize=64*1024;
const MAX_VENV_CONFIG:usize=8*1024;
const MAX_PROJECTION:usize=3000;
const CACHE_TTL:Duration=Duration::from_secs(30);

#[derive(Clone,Copy,Debug,Serialize,Deserialize,PartialEq,Eq)]
#[serde(rename_all="snake_case")]
pub enum RegisteredKind { CondaRoot, CondaEnvironment, Venv }
/// Explicit owner/device configuration, not an agent-visible structure.
/// If the owner opts into sharing an exact absolute executable path, it
/// still cannot confer authorization to execute or access outside the study.
#[derive(Clone,Debug,Serialize,Deserialize,PartialEq,Eq)]
#[serde(deny_unknown_fields)]
pub struct RegisteredEnvironment {
    pub id:String,pub kind:RegisteredKind,pub path:PathBuf,
    #[serde(default)]pub reveal_absolute_path:bool,
}
#[derive(Clone,Debug,Serialize,Deserialize,PartialEq,Eq)]
#[serde(deny_unknown_fields)]
pub struct EnvironmentCatalog {
    pub version:u32,pub environments:Vec<RegisteredEnvironment>,
}
impl Default for EnvironmentCatalog{
    fn default()->Self{Self{version:1,environments:vec![]}}
}
impl EnvironmentCatalog{
    pub fn validate(&self)->Result<()>{
        ensure!(self.version==1&&self.environments.len()<=MAX_ROOTS,"Invalid Python catalog schema or count");
        let mut ids=BTreeSet::new();let mut paths=BTreeSet::new();
        for item in &self.environments{
            ensure!(valid_label(&item.id)&&ids.insert(&item.id)&&valid_absolute(&item.path)&&paths.insert(&item.path),"Invalid or duplicated registered Python environment");
        }
        Ok(())
    }
}
pub fn catalog_path()->Result<PathBuf>{
    Ok(litshop_plugins::agent_profiles::default_registry_path()?.parent().context("Device configuration directory unavailable")?.join("python-environments.json"))
}
fn valid_label(value:&str)->bool{
    !value.is_empty()&&value.len()<=64&&!matches!(value,"."|"..")&&!value.starts_with('.')&&
        value.bytes().all(|b|b.is_ascii_alphanumeric()||matches!(b,b'_'|b'-'|b'.'))
}
fn valid_absolute(path:&Path)->bool{
    path.is_absolute()&&path.to_str().is_some_and(|s|s.len()<=1024&&!s.chars().any(char::is_control))
        && path.components().filter(|p|matches!(p,Component::Normal(_))).count()>0
        && !path.components().any(|p|matches!(p,Component::ParentDir|Component::CurDir))
}
fn home()->Option<PathBuf>{
    #[cfg(windows)] let v=std::env::var_os("USERPROFILE");
    #[cfg(not(windows))] let v=std::env::var_os("HOME");
    v.map(PathBuf::from).filter(|p|valid_absolute(p))
}
fn safe_text_path(path:&Path)->Option<String>{
    let text=path.to_str()?;
    (!text.is_empty()&&text.len()<=240&&!text.chars().any(char::is_control)).then(||text.replace('\\',"/"))
}
/// Paths usable to identify the intended interpreter without exposing a
/// user's home name. Device IDs remain logical locators for owner-registered
/// roots whose raw absolute path is not explicitly shared.
fn display_root(item:&RegisteredEnvironment,home:Option<&Path>)->String{
    if let Some(rel)=home.and_then(|h|item.path.strip_prefix(h).ok()){
        let prefix=if cfg!(windows){"%USERPROFILE%"}else{"$HOME"};
        if rel.as_os_str().is_empty(){return prefix.into()}
        if let Some(s)=safe_text_path(rel){return format!("{prefix}/{s}")}
    }
    if item.reveal_absolute_path{
        let username=home.and_then(Path::file_name).and_then(|s|s.to_str());
        let sensitive=item.path.components().any(|c|match c {
            Component::Normal(n)=>n.to_str().is_some_and(|n|username.is_some_and(|u|n.eq_ignore_ascii_case(u))||n.eq_ignore_ascii_case("Users")||n.eq_ignore_ascii_case("home")),
            _=>false,
        });
        if !sensitive{if let Some(path)=safe_text_path(&item.path){return path}}
    }
    format!("device-env:{}",item.id)
}

#[derive(Clone,Debug,Serialize,PartialEq,Eq)]
pub struct PythonObservation{
    pub name:String,
    pub environment_path:String,
    pub executable_path:Option<String>,
    pub executable_entry:&'static str,
    pub version:Option<String>,
    pub version_source:&'static str,
}
#[derive(Clone,Debug,Serialize,PartialEq,Eq)]
pub struct PythonEnvironmentSnapshot{
    pub system_python:Vec<PythonObservation>,
    pub conda:Vec<PythonObservation>,
    pub venv:Vec<PythonObservation>,
    pub registered_catalog:&'static str,
    pub observations_limited:bool,
}
impl Default for PythonEnvironmentSnapshot{
    fn default()->Self{Self{system_python:vec![],conda:vec![],venv:vec![],registered_catalog:"not_configured",observations_limited:false}}
}
impl PythonEnvironmentSnapshot{
    /// No observation timestamps in the projection; the environment manager
    /// can compare semantic content and deliver it only when it changes.
    pub fn projection(&self)->serde_json::Value{
        let mut snap=self.clone();
        loop{
            let value=serde_json::to_value(&snap).unwrap_or_else(|_|serde_json::json!({"observations_limited":true}));
            if serde_json::to_vec(&value).is_ok_and(|b|b.len()<=MAX_PROJECTION){return value}
            snap.observations_limited=true;
            if snap.conda.pop().is_some(){continue}
            // Preserve reviewed workspace venv first, remove optional device entries.
            if snap.venv.len()>1{snap.venv.pop();continue}
            if snap.system_python.pop().is_some(){continue}
            if snap.venv.pop().is_none(){return serde_json::json!({"observations_limited":true});}
        }
    }
}
fn version(raw:&str)->Option<String>{
    if raw.len()>32||raw.is_empty(){return None}
    let split=raw.bytes().position(|b|!(b.is_ascii_digit()||b==b'.')).unwrap_or(raw.len());
    let base=&raw[..split];let groups=base.split('.').collect::<Vec<_>>();
    if !(2..=4).contains(&groups.len())||groups.iter().any(|g|g.is_empty()||g.len()>4){return None}
    let rest=&raw[split..];
    if !rest.is_empty(){
        let suffix=["a","b","rc","post","dev"].iter().find_map(|key|rest.strip_prefix(key))?;
        if suffix.is_empty()||!suffix.bytes().all(|b|b.is_ascii_digit()){return None}
    }
    Some(raw.into())
}
fn venv_version(bytes:&[u8])->Option<(&'static str,String)>{
    let text=std::str::from_utf8(bytes).ok()?;
    let mut direct=Vec::new();let mut info=Vec::new();
    // Never interpret or return home, executable, command, environment vars,
    // or arbitrary keys from this project-supplied configuration document.
    for line in text.lines(){
        if let Some((key,value))=line.split_once('='){
            let raw=value.trim();
            match key.trim(){
                "version"=>{direct.push(version(raw));},
                "version_info"=>{
                    let normalized=raw.strip_suffix(".final.0").unwrap_or(raw);
                    info.push(version(normalized));
                },
                _=>{},
            }
        }
    }
    match (direct.as_slice(),info.as_slice()){
        ([Some(a)],[])=>Some(("pyvenv.cfg.version",a.clone())),
        ([],[Some(b)])=>Some(("pyvenv.cfg.version_info",b.clone())),
        ([Some(a)],[Some(b)]) if a==b=>Some(("pyvenv.cfg.version",a.clone())),
        _=>None,
    }
}

#[cfg(any(target_os="linux",target_os="macos",windows))]
fn venv(dir:&Dir,name:&str,root:&str)->Result<Option<PythonObservation>>{
    let Some(config)=dir.small_file("pyvenv.cfg",MAX_VENV_CONFIG)? else{return Ok(None)};
    let (folder,candidates):(&str,&[&str])=if cfg!(windows){("Scripts",&["python.exe"])}else{("bin",&["python","python3"])};
    let mut executable_path=None;let mut executable_entry="missing";
    if let Some(bin)=dir.child(folder)?{
        for candidate in candidates{
            if let Some(entry)=bin.entry(candidate)?{executable_path=Some(format!("{root}/{folder}/{candidate}"));executable_entry=entry;break}
        }
    }
    let v=venv_version(&config);
    Ok(Some(PythonObservation{name:name.to_owned(),environment_path:root.into(),executable_path,executable_entry,
        version:v.as_ref().map(|(_,s)|s.clone()),version_source:v.map(|(source,_)|source).unwrap_or("unknown")}))
}

#[cfg(any(target_os="linux",target_os="macos",windows))]
fn conda_env(dir:&Dir,name:&str,root:&str)->Result<Option<PythonObservation>>{
    let Some(meta)=dir.child("conda-meta")? else{return Ok(None)};
    let names=meta.names(MAX_DIR_SCAN)?;
    let mut versions=Vec::new();
    // Conda's installed-package record filename is authoritative metadata for
    // the package version; do not open package JSON (may contain channel URLs).
    for name in names{
        let Some(raw)=name.strip_prefix("python-").and_then(|s|s.strip_suffix(".json")) else{continue};
        let Some((raw,_build))=raw.split_once('-')else{continue};
        if let Some(v)=version(raw){if meta.entry(&name)?==Some("file"){versions.push(v)}}
        if versions.len()>1{break}
    }
    let (executable_path,entry)=if cfg!(windows){
        match dir.entry("python.exe")?{Some(k)=>(Some(format!("{root}/python.exe")),k),None=>(None,"missing")}
    }else if let Some(bin)=dir.child("bin")?{
        match bin.entry("python")?{Some(k)=>(Some(format!("{root}/bin/python")),k),None=>(None,"missing")}
    }else{(None,"missing")};
    let v=if versions.len()==1{versions.pop()}else{None};
    if executable_path.is_none()&&v.is_none(){return Ok(None)}
    Ok(Some(PythonObservation{name:name.into(),environment_path:root.into(),executable_path,executable_entry:entry,
        version_source:if v.is_some(){"conda_python_package_record_filename"}else{"unknown"},version:v}))
}

#[cfg(any(target_os="linux",target_os="macos"))]
fn system_python()->Option<PythonObservation>{
    let dir=Dir::open(Path::new("/usr/bin")).ok()?;
    let entry=dir.entry("python3").ok().flatten()?;
    let observed=if entry=="link_unresolved"{
        // Accept only a same-directory conventional target basename, without
        // following the symlink or opening an arbitrary interpreter.
        dir.link_name("python3").ok().flatten().and_then(|name|{
            let v=version(name.strip_prefix("python")?)?;
            (dir.entry(&name).ok().flatten()==Some("file")).then_some(v)
        })
    }else{None};
    Some(PythonObservation{name:"system-python3".into(),environment_path:"/usr/bin".into(),executable_path:Some("/usr/bin/python3".into()),executable_entry:entry,
        version_source:if observed.is_some(){"system_python_filename_major_minor"}else{"unknown"},version:observed})
}

#[cfg(any(target_os="linux",target_os="macos",windows))]
fn load_catalog()->Result<Option<EnvironmentCatalog>>{
    let path=catalog_path()?;
    let parent=path.parent().context("Device configuration directory unavailable")?;
    // Opening a non-existent configuration directory is normal on fresh
    // installation; no creation or discretionary filesystem writes here.
    let dir=match Dir::open(parent){
        Ok(dir)=>dir,
        Err(e) if e.downcast_ref::<std::io::Error>().is_some_and(|e|e.kind()==std::io::ErrorKind::NotFound)=>return Ok(None),
        Err(e)=>return Err(e),
    };
    let Some(bytes)=dir.owner_config_file("python-environments.json",MAX_CONFIG)?else{return Ok(None)};
    let catalog:EnvironmentCatalog=serde_json::from_slice(&bytes)?;catalog.validate()?;Ok(Some(catalog))
}

#[cfg(any(target_os="linux",target_os="macos",windows))]
fn registered(catalog:&EnvironmentCatalog,home:Option<&Path>,out:&mut PythonEnvironmentSnapshot){
    if catalog.validate().is_err(){out.registered_catalog="invalid";out.observations_limited=true;return}
    for item in &catalog.environments{
        if out.conda.len()+out.venv.len()>=MAX_ENVS{out.observations_limited=true;break}
        let result=(||->Result<()>{
            let root=display_root(item,home);let dir=Dir::open(&item.path)?;
            match item.kind{
                RegisteredKind::Venv=>if let Some(v)=venv(&dir,&item.id,&root)?{out.venv.push(v)},
                RegisteredKind::CondaEnvironment=>if let Some(v)=conda_env(&dir,&item.id,&root)?{out.conda.push(v)},
                RegisteredKind::CondaRoot=>{
                    if let Some(v)=conda_env(&dir,&format!("{}:base",item.id),&root)?{out.conda.push(v)}
                    if let Some(envs)=dir.child("envs")?{
                        for name in envs.names(256)?{
                            if out.conda.len()+out.venv.len()>=MAX_ENVS{out.observations_limited=true;break}
                            if !valid_label(&name){out.observations_limited=true;continue}
                            // One explicitly admitted root's immediate envs
                            // children only; no recursive filesystem scan.
                            match envs.child(&name){
                                Ok(Some(env))=>match conda_env(&env,&format!("{}:{name}",item.id),&format!("{root}/envs/{name}")){
                                    Ok(Some(v))=>out.conda.push(v),Ok(None)=>{},Err(_)=>out.observations_limited=true
                                },
                                Ok(None)=>{},Err(_)=>out.observations_limited=true,
                            }
                        }
                    }
                }
            }Ok(())
        })();
        if result.is_err(){out.observations_limited=true}
    }
}
#[cfg(any(target_os="linux",target_os="macos",windows))]
fn workspace(workspace:Option<&Path>,out:&mut PythonEnvironmentSnapshot){
    if let Some(root)=workspace{
        let result=(||->Result<Option<PythonObservation>>{
            let dir=Dir::open(root)?;
            if let Some(env)=dir.child(".venv")?{return venv(&env,"workspace:.venv",".venv")}
            Ok(None)
        })();
        match result{Ok(Some(v))=>out.venv.insert(0,v),Ok(None)=>{},Err(_)=>out.observations_limited=true}
    }
}
/// Explicit host-configured catalog for owner settings/test fixtures. No path
/// parameter originates from an agent payload.
pub fn observe_python_environment_with_catalog(workspace_root:Option<&Path>,catalog:&EnvironmentCatalog)->PythonEnvironmentSnapshot{
    let mut out=PythonEnvironmentSnapshot{registered_catalog:"loaded",..Default::default()};
    #[cfg(any(target_os="linux",target_os="macos"))]
    if let Some(p)=system_python(){out.system_python.push(p);}
    #[cfg(any(target_os="linux",target_os="macos",windows))]
    {registered(catalog,home().as_deref(),&mut out);workspace(workspace_root,&mut out);}
    #[cfg(not(any(target_os="linux",target_os="macos",windows)))]
    {let _=(workspace_root,catalog);out.registered_catalog="unsupported";out.observations_limited=true;}
    out
}
static DEVICE_CACHE:OnceLock<Mutex<Option<(Instant,PythonEnvironmentSnapshot)>>>=OnceLock::new();
fn device_snapshot()->PythonEnvironmentSnapshot{
    let Ok(mut cache)=DEVICE_CACHE.get_or_init(Default::default).lock()else{return PythonEnvironmentSnapshot{observations_limited:true,..Default::default()}};
    if let Some((t,value))=&*cache{if t.elapsed()<CACHE_TTL{return value.clone()}}
    let mut snapshot=PythonEnvironmentSnapshot::default();
    #[cfg(any(target_os="linux",target_os="macos"))]
    if let Some(p)=system_python(){snapshot.system_python.push(p);}
    #[cfg(any(target_os="linux",target_os="macos",windows))]
    match load_catalog(){Ok(Some(catalog))=>{snapshot.registered_catalog="loaded";registered(&catalog,home().as_deref(),&mut snapshot);},Ok(None)=>{},Err(_)=>{snapshot.registered_catalog="invalid_or_unavailable";snapshot.observations_limited=true;}}
    #[cfg(not(any(target_os="linux",target_os="macos",windows)))]
    {snapshot.registered_catalog="unsupported";snapshot.observations_limited=true;}
    *cache=Some((Instant::now(),snapshot.clone()));snapshot
}
fn paths_overlap(a:&Path,b:&Path)->bool{
    #[cfg(not(windows))] {a.starts_with(b)||b.starts_with(a)}
    #[cfg(windows)] {
        let normalize=|p:&Path|{let v=p.to_string_lossy().replace('\\',"/").to_lowercase();v.trim_start_matches("//?/").trim_end_matches('/').to_owned()};
        let a=normalize(a);let b=normalize(b);
        a==b||a.strip_prefix(&b).is_some_and(|s|s.starts_with('/'))||b.strip_prefix(&a).is_some_and(|s|s.starts_with('/'))
    }
}
/// Actual provider for the shared environment manager. Device discovery is
/// shared across tasks for 30 seconds; the reviewed workspace .venv check
/// touches only a few fixed metadata objects and never follows a link.
pub fn observe_python_environment(workspace_root:Option<&Path>)->PythonEnvironmentSnapshot{
    let overlaps=workspace_root.is_some_and(|root|catalog_path().ok().and_then(|p|p.parent().map(Path::to_owned)).is_some_and(|p|paths_overlap(root,&p)));
    let mut out=if overlaps{
        // An Agent-editable workspace must not turn its own registry file
        // into host-approved authority to inspect other directories.
        let mut snapshot=PythonEnvironmentSnapshot{registered_catalog:"workspace_overlaps_device_config",observations_limited:true,..Default::default()};
        #[cfg(any(target_os="linux",target_os="macos"))]
        if let Some(p)=system_python(){snapshot.system_python.push(p);}
        snapshot
    }else{device_snapshot()};
    #[cfg(any(target_os="linux",target_os="macos",windows))]
    workspace(workspace_root,&mut out);
    #[cfg(not(any(target_os="linux",target_os="macos",windows)))]
    let _=workspace_root;
    out
}


#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    #[test]fn versions_ignore_paths_and_unknown_ambiguous_records(){
        assert_eq!(venv_version(b"home = /home/SECRET/python\nversion = 3.13.1\ncommand = password unavailable").unwrap().1,"3.13.1");
        assert_eq!(venv_version(b"version_info = 3.13.1.final.0").unwrap().1,"3.13.1");
        for bytes in [b"version = 3.13.SECRET".as_slice(),b"version = 3.13.1\nversion = 3.13.2",b"version = 3.13.1\nversion_info = 3.12.0.final.0"]{assert!(venv_version(bytes).is_none());}
    }
    #[cfg(any(target_os="linux",target_os="macos",windows))]
    #[test]fn actual_registered_and_workspace_observation_with_confined_metadata()->Result<()>{
        let t=tempfile::tempdir()?;let root=t.path().canonicalize()?;
        let workspace_path=root.join("workspace");let env=workspace_path.join(".venv");
        let folder=if cfg!(windows){"Scripts"}else{"bin"};let executable=if cfg!(windows){"python.exe"}else{"python"};
        fs::create_dir_all(env.join(folder))?;
        fs::write(env.join("pyvenv.cfg"),b"home = /private/password=TOP_SECRET\nversion = 3.12.8\ncommand = malicious.exe")?;
        fs::write(env.join(folder).join(executable),b"DO NOT EXECUTE THIS FIXTURE")?;
        let conda=root.join("registered-conda");let prefix=conda.join("envs/science");
        fs::create_dir_all(prefix.join("conda-meta"))?;
        fs::write(prefix.join("conda-meta/python-3.11.9-build.json"),br#"{"url":"SECRET_CHANNEL"}"#)?;
        if cfg!(windows){fs::write(prefix.join("python.exe"),b"not executed")?;}else{fs::create_dir(prefix.join("bin"))?;fs::write(prefix.join("bin/python"),b"not executed")?;}
        let catalog=EnvironmentCatalog{version:1,environments:vec![RegisteredEnvironment{id:"registered".into(),kind:RegisteredKind::CondaRoot,path:conda,reveal_absolute_path:false}]};
        let result=observe_python_environment_with_catalog(Some(&workspace_path),&catalog);
        assert_eq!(result.venv[0].version.as_deref(),Some("3.12.8"));
        assert_eq!(result.venv[0].executable_path.as_deref(),Some(format!(".venv/{folder}/{executable}").as_str()));
        assert_eq!(result.conda[0].version.as_deref(),Some("3.11.9"));
        assert!(result.conda[0].environment_path.starts_with("device-env:registered/envs/science")||result.conda[0].environment_path.starts_with("$HOME/")||result.conda[0].environment_path.starts_with("%USERPROFILE%/"));
        let wire=serde_json::to_string(&result.projection())?;
        assert!(!wire.contains("TOP_SECRET")&&!wire.contains("SECRET_CHANNEL")&&!wire.contains("malicious.exe")&&!wire.contains(&root.to_string_lossy().to_string()));
        assert!(wire.len()<=MAX_PROJECTION);
        let system=observe_python_environment(None);
        #[cfg(target_os="linux")] if Path::new("/usr/bin/python3").exists(){assert!(system.system_python.iter().any(|e|e.executable_path.as_deref()==Some("/usr/bin/python3")));}
        Ok(())
    }
    #[cfg(any(target_os="linux",target_os="macos"))]
    #[test]fn links_are_never_followed_for_configuration_or_environment_roots()->Result<()>{
        use std::os::unix::fs::symlink;
        let t=tempfile::tempdir()?;let root=t.path().canonicalize()?;
        let outside=root.join("outside");fs::create_dir_all(outside.join("bin"))?;
        fs::write(outside.join("pyvenv.cfg"),b"version = 9.99.9")?;
        let ws=root.join("ws");fs::create_dir(&ws)?;
        symlink(&outside,ws.join(".venv"))?;
        let out=observe_python_environment_with_catalog(Some(&ws),&EnvironmentCatalog::default());
        assert!(out.venv.is_empty()&&out.observations_limited);
        fs::remove_file(ws.join(".venv"))?;fs::create_dir_all(ws.join(".venv/bin"))?;
        symlink(outside.join("pyvenv.cfg"),ws.join(".venv/pyvenv.cfg"))?;
        let out=observe_python_environment_with_catalog(Some(&ws),&EnvironmentCatalog::default());
        assert!(out.venv.is_empty()&&out.observations_limited);
        fs::remove_file(ws.join(".venv/pyvenv.cfg"))?;
        fs::write(ws.join(".venv/pyvenv.cfg"),b"version = 3.13.0")?;
        symlink("/unreadable/SECRET",ws.join(".venv/bin/python"))?;
        let out=observe_python_environment_with_catalog(Some(&ws),&EnvironmentCatalog::default());
        assert_eq!(out.venv[0].executable_entry,"link_unresolved");assert_eq!(out.venv[0].executable_path.as_deref(),Some(".venv/bin/python"));
        assert!(!serde_json::to_string(&out.projection())?.contains("SECRET"));Ok(())
    }
}
