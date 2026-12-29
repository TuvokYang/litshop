//! Private owner-visible archive of actual ACP requests and responses. This
//! is not an attachable conversation, a grant, or a replay queue.
use crate::turn_telemetry::TurnOutcome;
use anyhow::{ensure,Context,Result};
use serde::{Serialize,Deserialize,de::DeserializeOwned};
use sha2::{Sha256,Digest};
use std::{fs,io::{Read,Write},path::{Path,PathBuf},time::{SystemTime,UNIX_EPOCH}};
const MAX_INPUT:usize=512*1024;
const MAX_OUTPUT:usize=8*1024*1024;
const MAX_FILE:usize=MAX_OUTPUT*6+4096; // JSON escaping worst case
const MAX_SCAN:u64=512*1024*1024;
const MAX_ENTRIES:usize=100_000;
fn valid_id(v:&str)->bool{!v.is_empty()&&v.len()<=128&&v.bytes().all(|b|b.is_ascii_alphanumeric()||b==b'-'||b==b'_')}
fn uuid(v:&str)->bool{uuid::Uuid::parse_str(v).is_ok_and(|u|u.get_version_num()==4&&u.to_string()==v)}
fn hash(v:&[u8])->String{format!("{:x}",Sha256::digest(v))}
fn time()->u64{SystemTime::now().duration_since(UNIX_EPOCH).ok().and_then(|v|u64::try_from(v.as_millis()).ok()).unwrap_or(0)}
#[derive(Clone,Debug,Default,PartialEq,Eq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TranscriptScope{
    pub project_id:Option<String>, pub project_revision:Option<u64>,
    pub task_id:Option<String>,pub task_attempt_id:Option<String>,
}
impl TranscriptScope{
    pub(crate) fn validate(&self)->Result<()>{
        ensure!(self.project_id.is_some()==self.project_revision.is_some()&&self.task_id.is_some()==self.task_attempt_id.is_some()
            &&self.project_id.as_deref().is_none_or(valid_id)&&self.project_revision.is_none_or(|v|v>0)
            &&self.task_id.as_deref().is_none_or(valid_id)&&self.task_attempt_id.as_deref().is_none_or(uuid)
            &&(self.task_id.is_none()||self.project_id.is_some()),"invalid transcript scope");Ok(())
    }
}
#[derive(Clone,PartialEq,Eq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TranscriptSummary{
    pub local_id:String,pub session_epoch:String,pub turn:u64,pub scope:TranscriptScope,
    pub started_at_unix_ms:u64,pub outcome:Option<TurnOutcome>,pub telemetry_id:Option<String>,
    /// Bounded owner-visible preview, never the provider wire or tool payload.
    pub request_preview:String,
}
impl std::fmt::Debug for TranscriptSummary{
    fn fmt(&self,f:&mut std::fmt::Formatter<'_>)->std::fmt::Result{
        f.debug_struct("TranscriptSummary").field("session_epoch",&self.session_epoch).field("turn",&self.turn).field("scope",&self.scope).field("outcome",&self.outcome).finish_non_exhaustive()
    }
}
fn request_preview(text:&str)->String{
    let mut out=String::new();
    for c in text.trim().chars().take(97){
        if out.chars().count()>=96{out.push('…');break;}
        out.push(if c.is_whitespace()||c.is_control(){' '}else{c});
    }out
}
#[derive(Clone,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TranscriptStart{
    pub local_id:String,pub session_epoch:String,pub turn:u64,pub scope:TranscriptScope,
    pub started_at_unix_ms:u64,pub user_text:String,
}
#[derive(Clone,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TranscriptTerminal{
    pub start_sha256:String,pub outcome:TurnOutcome,pub ended_at_unix_ms:u64,
    pub assistant_text:String,pub truncated:bool,pub telemetry_id:Option<String>,
}
#[derive(Clone)]
pub struct TranscriptRecord{pub start:TranscriptStart,pub terminal:Option<TranscriptTerminal>}
impl TranscriptRecord{
    pub fn summary(&self)->TranscriptSummary{TranscriptSummary{local_id:self.start.local_id.clone(),session_epoch:self.start.session_epoch.clone(),turn:self.start.turn,scope:self.start.scope.clone(),started_at_unix_ms:self.start.started_at_unix_ms,outcome:self.terminal.as_ref().map(|t|t.outcome),telemetry_id:self.terminal.as_ref().and_then(|t|t.telemetry_id.clone()),request_preview:request_preview(&self.start.user_text)}}
}
fn private_dir(path:&Path,create:bool,private:bool)->Result<()>{
    if create{
        let mut b=fs::DirBuilder::new();
        #[cfg(unix)]{use std::os::unix::fs::DirBuilderExt;b.mode(0o700);}
        match b.create(path){Ok(())=>{},Err(e)if e.kind()==std::io::ErrorKind::AlreadyExists=>{},Err(e)=>return Err(e.into())}
    }
    let m=fs::symlink_metadata(path)?;
    ensure!(m.is_dir()&&!m.file_type().is_symlink(),"transcript directory invalid");
    #[cfg(unix)]{use std::os::unix::fs::{MetadataExt,PermissionsExt};ensure!(m.uid()==unsafe{libc::geteuid()}&&(!private||m.permissions().mode()&0o077==0),"transcript directory not private");}
    #[cfg(windows)]{use std::os::windows::fs::MetadataExt;ensure!(m.file_attributes()&0x400==0,"transcript directory reparse point");}
    let _=private;Ok(())
}
fn sync_dir(p:&Path)->Result<()>{#[cfg(unix)]fs::File::open(p)?.sync_all()?;let _=p;Ok(())}
fn check_file(m:&fs::Metadata)->Result<()>{
    ensure!(m.is_file()&&!m.file_type().is_symlink()&&m.len()<=MAX_FILE as u64,"invalid transcript file");
    #[cfg(unix)]{use std::os::unix::fs::{MetadataExt,PermissionsExt};ensure!(m.uid()==unsafe{libc::geteuid()}&&m.nlink()==1&&m.permissions().mode()&0o077==0,"transcript file not private");}
    #[cfg(windows)]{use std::os::windows::fs::MetadataExt;ensure!(m.file_attributes()&0x400==0,"transcript file reparse point");}
    Ok(())
}
#[derive(Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope<T>{format:u32,sha256:String,record:T}
fn publish<T:Serialize>(path:&Path,record:&T)->Result<()>{
    let envelope=Envelope{format:1,sha256:hash(&serde_json::to_vec(record)?),record};
    let bytes=serde_json::to_vec(&envelope)?;
    ensure!(bytes.len()<=MAX_FILE,"transcript size exceeds limit");
    let parent=path.parent().context("archive parent missing")?;
    let mut f=tempfile::NamedTempFile::new_in(parent)?;
    f.write_all(&bytes)?;f.as_file().sync_all()?;
    f.persist_noclobber(path).map_err(|_|anyhow::anyhow!("transcript archive already exists or unavailable"))?.sync_all()?;
    sync_dir(parent)
}
fn read<T:Serialize+DeserializeOwned>(path:&Path)->Result<T>{
    let before=fs::symlink_metadata(path)?;check_file(&before)?;
    let mut o=fs::OpenOptions::new();o.read(true);
    #[cfg(unix)]{use std::os::unix::fs::OpenOptionsExt;o.custom_flags(libc::O_NOFOLLOW|libc::O_NONBLOCK);}
    #[cfg(windows)]{use std::os::windows::fs::OpenOptionsExt;o.custom_flags(0x00200000);}
    let f=o.open(path)?;let opened=f.metadata()?;check_file(&opened)?;
    #[cfg(unix)]{use std::os::unix::fs::MetadataExt;ensure!(before.dev()==opened.dev()&&before.ino()==opened.ino(),"transcript file changed");}
    let mut bytes=Vec::new();f.take(MAX_FILE as u64+1).read_to_end(&mut bytes)?;
    ensure!(bytes.len()<=MAX_FILE,"transcript size exceeds limit");
    let v:Envelope<T>=serde_json::from_slice(&bytes)?;
    ensure!(v.format==1&&hash(&serde_json::to_vec(&v.record)?)==v.sha256,"transcript integrity failure");Ok(v.record)
}
fn validate_start(s:&TranscriptStart)->Result<()>{
    ensure!(valid_id(&s.local_id)&&uuid(&s.session_epoch)&&s.turn>0&&!s.user_text.trim().is_empty()&&s.user_text.len()<=MAX_INPUT,"invalid transcript start");
    s.scope.validate()?;
    ensure!(s.scope.task_attempt_id.as_ref().is_none_or(|v|v==&s.local_id),"task attempt does not match session");
    Ok(())
}
#[derive(Clone)]
pub struct TurnTranscriptStore{root:PathBuf}
impl TurnTranscriptStore{
    pub fn open(base:&Path)->Result<Self>{
        ensure!(base.is_absolute(),"absolute transcript directory required");private_dir(base,false,false)?;
        let root=base.join("turn-transcripts-v1");private_dir(&root,true,true)?;sync_dir(base)?;Ok(Self{root})
    }
    pub fn default_device()->Result<Self>{
        let p=crate::agent_profiles::default_registry_path()?;
        let base=p.parent().context("device configuration unavailable")?;
        // The registry can be supplied by an external owner/test path; a
        // legitimate first use need not already have a device litshop dir.
        // Create only the standard device configuration root/leaf, after
        // checking ordinary owned parents, never arbitrary Agent paths.
        let config=base.parent().context("device configuration parent unavailable")?;
        match fs::symlink_metadata(config){
            Ok(_)=>private_dir(config,false,false)?,
            Err(e)if e.kind()==std::io::ErrorKind::NotFound=>{
                let parent=config.parent().context("device configuration ancestor unavailable")?;
                private_dir(parent,false,false)?;private_dir(config,true,true)?;sync_dir(parent)?;
            },
            Err(e)=>return Err(e.into()),
        }
        match fs::symlink_metadata(base){
            Ok(_)=>private_dir(base,false,false)?,
            Err(e)if e.kind()==std::io::ErrorKind::NotFound=>{private_dir(base,true,true)?;sync_dir(config)?;},
            Err(e)=>return Err(e.into()),
        }
        Self::open(base)
    }
    /// Read-only discovery: an unused archive is simply absent, not an
    /// instruction to create directories or initialize a provider.
    pub fn device_existing()->Result<Option<Self>>{
        let p=crate::agent_profiles::default_registry_path()?;
        let base=p.parent().context("device configuration unavailable")?;
        match fs::symlink_metadata(base){Ok(_)=>private_dir(base,false,false)?,Err(e)if e.kind()==std::io::ErrorKind::NotFound=>return Ok(None),Err(e)=>return Err(e.into())}
        let root=base.join("turn-transcripts-v1");
        match fs::symlink_metadata(&root){Ok(_)=>{private_dir(&root,false,true)?;Ok(Some(Self{root}))},Err(e)if e.kind()==std::io::ErrorKind::NotFound=>Ok(None),Err(e)=>Err(e.into())}
    }
    fn epoch_dir(&self,epoch:&str,create:bool)->Result<PathBuf>{
        ensure!(uuid(epoch),"invalid transcript epoch");private_dir(&self.root,false,true)?;
        let dir=self.root.join(epoch);private_dir(&dir,create,true)?;
        if create{sync_dir(&self.root)?;} Ok(dir)
    }
    pub(crate) fn begin(&self,local_id:String,session_epoch:String,turn:u64,scope:TranscriptScope,user_text:String)->Result<TranscriptStart>{
        let s=TranscriptStart{local_id,session_epoch,turn,scope,started_at_unix_ms:time(),user_text};validate_start(&s)?;
        let dir=self.epoch_dir(&s.session_epoch,true)?;
        publish(&dir.join(format!("{turn}.start.json")),&s)?;Ok(s)
    }
    pub(crate) fn finish(&self,start:&TranscriptStart,outcome:TurnOutcome,text:String,truncated:bool,telemetry_id:Option<String>)->Result<()>{
        ensure!(text.len()<=MAX_OUTPUT&&telemetry_id.as_deref().is_none_or(uuid),"invalid transcript terminal");
        let dir=self.epoch_dir(&start.session_epoch,false)?;
        let actual:TranscriptStart=read(&dir.join(format!("{}.start.json",start.turn)))?;
        let digest=hash(&serde_json::to_vec(start)?);ensure!(digest==hash(&serde_json::to_vec(&actual)?),"transcript start changed");
        let terminal=TranscriptTerminal{start_sha256:digest,outcome,ended_at_unix_ms:time(),assistant_text:text,truncated,telemetry_id};
        publish(&dir.join(format!("{}.end.json",start.turn)),&terminal)
    }
    pub fn read(&self,epoch:&str,turn:u64)->Result<TranscriptRecord>{
        ensure!(turn>0,"invalid transcript turn");
        let dir=self.epoch_dir(epoch,false)?;
        let start:TranscriptStart=read(&dir.join(format!("{turn}.start.json")))?;validate_start(&start)?;
        ensure!(start.session_epoch==epoch&&start.turn==turn,"transcript identity mismatch");
        let terminal=match read::<TranscriptTerminal>(&dir.join(format!("{turn}.end.json"))){
            Ok(t)=>{ensure!(t.start_sha256==hash(&serde_json::to_vec(&start)?)&&t.assistant_text.len()<=MAX_OUTPUT&&t.telemetry_id.as_deref().is_none_or(uuid),"transcript terminal identity mismatch");Some(t)},
            Err(e)if e.downcast_ref::<std::io::Error>().is_some_and(|e|e.kind()==std::io::ErrorKind::NotFound)=>None,
            Err(e)=>return Err(e)
        };Ok(TranscriptRecord{start,terminal})
    }
    fn summaries(&self,limit:usize,mut matches:impl FnMut(&TranscriptStart)->bool)->Result<Vec<TranscriptSummary>>{
        ensure!((1..=1024).contains(&limit),"invalid transcript list limit");private_dir(&self.root,false,true)?;
        let mut entries=0usize;let mut bytes=0u64;let mut out=std::collections::BTreeMap::new();
        for ep in fs::read_dir(&self.root)?{
            let ep=ep?;entries+=1;ensure!(entries<=MAX_ENTRIES,"transcript scan entry budget");
            let epoch=ep.file_name().to_string_lossy().into_owned();if !uuid(&epoch){continue}
            let dir=self.epoch_dir(&epoch,false)?;
            for f in fs::read_dir(dir)?{
                let f=f?;entries+=1;ensure!(entries<=MAX_ENTRIES,"transcript scan entry budget");
                let name=f.file_name().to_string_lossy().into_owned();
                let Some(turn)=name.strip_suffix(".start.json").and_then(|v|v.parse::<u64>().ok())else{continue};
                let m=fs::symlink_metadata(f.path())?;check_file(&m)?;
                bytes=bytes.checked_add(m.len()).context("transcript scan overflow")?;
                ensure!(bytes<=MAX_SCAN,"transcript scan byte budget");
                let s:TranscriptStart=read(&f.path())?;validate_start(&s)?;
                ensure!(s.session_epoch==epoch&&s.turn==turn,"transcript identity mismatch");
                if !matches(&s){continue}
                // Count terminal bytes before decoding potentially large output.
                let end=ep.path().join(format!("{turn}.end.json"));
                match fs::symlink_metadata(end){Ok(m)=>{check_file(&m)?;bytes=bytes.checked_add(m.len()).context("transcript scan overflow")?;},Err(e)if e.kind()==std::io::ErrorKind::NotFound=>{},Err(e)=>return Err(e.into())}
                ensure!(bytes<=MAX_SCAN,"transcript scan byte budget");
                let summary=self.read(&epoch,turn)?.summary();
                out.insert((s.started_at_unix_ms,epoch.clone(),turn),summary);
                if out.len()>limit{out.pop_first();}
            }
        }
        Ok(out.into_values().rev().collect())
    }
    pub fn list_attempt(&self,project_id:&str,task_id:&str,attempt_id:&str,limit:usize)->Result<Vec<TranscriptSummary>>{
        ensure!(valid_id(project_id)&&valid_id(task_id)&&uuid(attempt_id),"invalid transcript attempt");
        self.summaries(limit,|s|s.scope.project_id.as_deref()==Some(project_id)&&s.scope.task_id.as_deref()==Some(task_id)&&s.scope.task_attempt_id.as_deref()==Some(attempt_id))
    }
    pub fn list_task(&self,project_id:&str,task_id:&str,limit:usize)->Result<Vec<TranscriptSummary>>{
        ensure!(valid_id(project_id)&&valid_id(task_id),"invalid transcript task");
        self.summaries(limit,|s|s.scope.project_id.as_deref()==Some(project_id)&&s.scope.task_id.as_deref()==Some(task_id))
    }
    pub fn list_project(&self,project_id:&str,limit:usize)->Result<Vec<TranscriptSummary>>{
        ensure!(valid_id(project_id),"invalid transcript project");
        self.summaries(limit,|s|s.scope.project_id.as_deref()==Some(project_id))
    }
    pub fn list_session(&self,local_id:&str,limit:usize)->Result<Vec<TranscriptSummary>>{
        ensure!(valid_id(local_id),"invalid transcript session");self.summaries(limit,|s|s.local_id==local_id)
    }
    /// Owner history discovery. Same local numeric label across process
    /// restarts is not the same conversation epoch; group by session_epoch.
    pub fn list_recent(&self,limit:usize)->Result<Vec<TranscriptSummary>>{
        self.summaries(limit,|_|true)
    }
    /// Cursor is a previously observed immutable record identity, not a
    /// filesystem path. Newer turns arriving between pages cannot shift
    /// older records into a duplicate offset.
    pub fn list_ordinary_before(&self,limit:usize,before:Option<&TranscriptSummary>)->Result<Vec<TranscriptSummary>>{
        if let Some(c)=before{ensure!(uuid(&c.session_epoch)&&c.turn>0&&c.scope.task_id.is_none(),"invalid archive page cursor");}
        self.summaries(limit,|s|s.scope.task_id.is_none()&&before.is_none_or(|c|(s.started_at_unix_ms,s.session_epoch.as_str(),s.turn)<(c.started_at_unix_ms,c.session_epoch.as_str(),c.turn)))
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn stable_ordinary_page_never_includes_task_or_duplicates(){
        let dir=tempfile::tempdir().unwrap();let store=TurnTranscriptStore::open(dir.path()).unwrap();
        let epoch=uuid::Uuid::new_v4().to_string();let local=uuid::Uuid::new_v4().to_string();
        for t in 1..=5{store.begin(local.clone(),epoch.clone(),t,TranscriptScope::default(),format!("Turn {t}")).unwrap();}
        let task=uuid::Uuid::new_v4().to_string();let scope=TranscriptScope{project_id:Some("p".into()),project_revision:Some(1),task_id:Some("t".into()),task_attempt_id:Some(task.clone())};
        store.begin(task.clone(),uuid::Uuid::new_v4().to_string(),1,scope,"task".into()).unwrap();
        let first=store.list_ordinary_before(2,None).unwrap();assert_eq!(first.iter().map(|r|r.turn).collect::<Vec<_>>(),vec![5,4]);
        store.begin(local.clone(),epoch,6,TranscriptScope::default(),"newer".into()).unwrap();
        let second=store.list_ordinary_before(2,first.last()).unwrap();assert_eq!(second.iter().map(|r|r.turn).collect::<Vec<_>>(),vec![3,2]);
        let last=store.list_ordinary_before(2,second.last()).unwrap();assert_eq!(last.len(),1);assert_eq!(last[0].turn,1);
        assert_eq!(store.list_task("p","t",10).unwrap().len(),1);
    }

    #[test]
    fn durable_exact_scope_no_replay_and_integrity(){
        let dir=tempfile::tempdir().unwrap();let store=TurnTranscriptStore::open(dir.path()).unwrap();
        let local=uuid::Uuid::new_v4().to_string();let epoch=uuid::Uuid::new_v4().to_string();
        let scope=TranscriptScope{project_id:Some("project".into()),project_revision:Some(7),task_id:Some("task".into()),task_attempt_id:Some(local.clone())};
        let start=store.begin(local.clone(),epoch.clone(),1,scope.clone(),"owner text".into()).unwrap();
        assert!(store.begin(local.clone(),epoch.clone(),1,scope.clone(),"replacement".into()).is_err());
        drop(store);
        let store=TurnTranscriptStore::open(dir.path()).unwrap();
        let record=store.read(&epoch,1).unwrap();assert_eq!(record.start.user_text,"owner text");assert!(record.terminal.is_none());
        let receipt=uuid::Uuid::new_v4().to_string();
        store.finish(&start,TurnOutcome::Completed,"answer".into(),false,Some(receipt.clone())).unwrap();
        assert!(store.finish(&start,TurnOutcome::Completed,"overwrite".into(),false,None).is_err());
        let record=store.read(&epoch,1).unwrap();assert_eq!(record.terminal.unwrap().assistant_text,"answer");
        let summaries=store.list_attempt("project","task",&local,10).unwrap();
        assert_eq!(summaries.len(),1);assert_eq!(summaries[0].telemetry_id.as_ref(),Some(&receipt));
        assert!(store.list_project("different",10).unwrap().is_empty());
        let other_epoch=uuid::Uuid::new_v4().to_string();
        store.begin(local.clone(),other_epoch.clone(),1,scope,"independent".into()).unwrap();
        assert_eq!(store.list_session(&local,10).unwrap().len(),2);
        assert!(store.read("../private",1).is_err());
        let path=store.root.join(epoch).join("1.end.json");let bytes=fs::read(&path).unwrap();
        fs::write(&path,String::from_utf8(bytes).unwrap().replace("answer","forged")).unwrap();
        assert!(store.read(start.session_epoch.as_str(),1).is_err());
        assert!(store.list_attempt("project","task",&local,10).is_err());
    }
}
