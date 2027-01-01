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
/// A compact, order-independent digest of immutable task starts through a
/// particular cursor. Detects backdated/same-timestamp insertions or removal
/// inside an already scanned prefix without reading assistant payloads.
#[derive(Clone,Copy,Default,Debug,PartialEq,Eq)]
pub struct TaskArchiveStamp{count:u64,digest:[u8;32]}
impl TaskArchiveStamp{
    fn add(&mut self,digest:[u8;32]){self.count+=1;for(a,b)in self.digest.iter_mut().zip(digest){*a^=b;}}
}
pub struct TaskArchivePage{
    pub rows:Vec<TranscriptSummary>,pub more:bool,pub stamp:TaskArchiveStamp,pub archive_changed:bool,
}
#[derive(Clone)]
pub struct TranscriptRecord{pub start:TranscriptStart,pub terminal:Option<TranscriptTerminal>}
/// Snapshot identity for an already verified owner-selected actor epoch.
#[derive(Clone,Debug,PartialEq,Eq)]
pub struct FrozenTranscriptTurn {
    pub epoch:String,pub turn:u64,
    start_sha256:String,terminal_sha256:Option<String>,
}
/// Immutable identities of one complete, independently launched chat epoch.
/// No prompt, result, model ID or executable configuration is exposed by
/// this type. This is a capture receipt only, not authority to summarize,
/// stage, send or switch a session.
#[derive(Clone,PartialEq,Eq)]
pub struct FrozenIndependentEpoch{
    local:String,epoch:String,through:u64,turns:Vec<FrozenTranscriptTurn>,sha256:String,
}
impl FrozenIndependentEpoch{
    pub fn through_turn(&self)->u64{self.through}
    pub fn turn_count(&self)->usize{self.turns.len()}
    pub fn sha256(&self)->&str{&self.sha256}
}
impl FrozenTranscriptTurn{
    fn from_record(record:&TranscriptRecord)->Result<Self>{
        Ok(Self{epoch:record.start.session_epoch.clone(),turn:record.start.turn,
            start_sha256:hash(&serde_json::to_vec(&record.start)?),
            terminal_sha256:record.terminal.as_ref().map(|v|serde_json::to_vec(v).map(|b|hash(&b))).transpose()?})
    }
}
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
        Self::open_existing(p.parent().context("device configuration unavailable")?)
    }
    /// Host-resolved, reviewed local configuration base. No creation and no
    /// remote path argument; the application binds this root independently.
    pub fn open_existing(base:&Path)->Result<Option<Self>>{
        ensure!(base.is_absolute(),"absolute reviewed transcript base required");
        match fs::symlink_metadata(base){Ok(_)=>private_dir(base,false,false)?,Err(e)if e.kind()==std::io::ErrorKind::NotFound=>return Ok(None),Err(e)=>return Err(e.into())}
        let root=base.join("turn-transcripts-v1");
        match fs::symlink_metadata(&root){Ok(_)=>{private_dir(&root,false,true)?;Ok(Some(Self{root}))},Err(e)if e.kind()==std::io::ErrorKind::NotFound=>Ok(None),Err(e)=>Err(e.into())}
    }
    fn epoch_dir(&self,epoch:&str,create:bool)->Result<PathBuf>{
        ensure!(uuid(epoch),"invalid transcript epoch");private_dir(&self.root,false,true)?;
        let dir=self.root.join(epoch);private_dir(&dir,create,true)?;
        if create{sync_dir(&self.root)?;} Ok(dir)
    }
    // Small immutable receipt only; never rewrite a conversation to store a summary.
    pub(crate) fn persist_compaction(&self,epoch:&str,id:&str,r:&crate::context_compaction::AcceptedSummary)->Result<()>{
        ensure!(uuid(id),"Invalid compaction receipt ID");
        publish(&self.epoch_dir(epoch,false)?.join(format!("{id}.compact")),r)
    }
    pub(crate) fn read_compaction(&self,epoch:&str,id:&str)->Result<crate::context_compaction::AcceptedSummary>{
        ensure!(uuid(id),"Invalid compaction receipt ID");
        read(&self.epoch_dir(epoch,false)?.join(format!("{id}.compact")))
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
    /// Freeze only exact scheduler-activated epoch directories, in supplied
    /// journal order. No global enumeration or unrelated user conversations.
    /// New records/terminal publication after capture require a fresh view.
    pub fn freeze_coordinator_turns(&self,local:&str,project:&str,epochs:&[(String,u64)])->Result<Vec<FrozenTranscriptTurn>>{
        ensure!(valid_id(project)&&epochs.len()<=1024,"Invalid exact transcript selection");
        let scoped=epochs.iter().map(|(epoch,generation)|(epoch.clone(),TranscriptScope{project_id:Some(project.into()),
            project_revision:Some(*generation),task_id:None,task_attempt_id:None})).collect::<Vec<_>>();
        self.freeze_scoped_turns(local,&scoped,false,|_|Ok(()))
    }
    /// Exact already-receipted task epoch, not discovery by user text or an
    /// arbitrary archive path. This reads only that one epoch directory.
    pub fn freeze_task_attempt_turns(&self,project:&str,generation:u64,task:&str,attempt:&str,epoch:&str)->Result<Vec<FrozenTranscriptTurn>>{
        ensure!(uuid(task)&&uuid(attempt),"Invalid child task transcript scope");
        let scope=TranscriptScope{project_id:Some(project.into()),project_revision:Some(generation),
            task_id:Some(task.into()),task_attempt_id:Some(attempt.into())};
        self.freeze_scoped_turns(attempt,&[(epoch.to_owned(),scope)],false,|_|Ok(()))
    }
    /// A live SessionManager supplies the host-only independent launch
    /// observation. The owning research adapter must revalidate that actor
    /// and its held chat catalog before and after this read. No arbitrary
    /// user/model epoch argument or cross-device discovery.
    pub fn capture_independent_epoch(&self,source:&crate::acp_sessions::IndependentCompactionSource,
        result_guard:&crate::execution_result_guard::ResultGuard,current:&dyn Fn()->bool)->Result<FrozenIndependentEpoch>{
        self.freeze_independent_bound(source.chat_id(),source.epoch(),source.through_turn(),result_guard,current)
    }
    fn freeze_independent_bound(&self,local:&str,epoch:&str,through:u64,
        result_guard:&crate::execution_result_guard::ResultGuard,current:&dyn Fn()->bool)->Result<FrozenIndependentEpoch>{
        ensure!(uuid(local)&&uuid(epoch)&&(2..=1024).contains(&through)&&current(),"Independent archive identity unavailable");
        let turns=self.freeze_scoped_turns(local,&[(epoch.into(),TranscriptScope::default())],true,|record|{
            ensure!(current(),"Independent archive capture cancelled");
            let terminal=record.terminal.as_ref().context("Independent turn not terminal")?;
            ensure!(!terminal.truncated,"Incomplete independent turn cannot be captured");
            // Transcript starts/ends carry visible text only. Verify it at
            // the existing disclosure boundary and retain only its immutable
            // identity here. Never read tool payloads or hidden provider data.
            result_guard.check_bytes(record.start.user_text.as_bytes())?;
            result_guard.check_bytes(terminal.assistant_text.as_bytes())
        })?;
        ensure!(turns.len() as u64==through&&turns.iter().enumerate().all(|(i,t)|t.epoch==epoch&&t.turn==i as u64+1)
            &&current(),"Incomplete, stale or restored-prefix independent epoch");
        let mut h=Sha256::new();h.update(b"litshop.independent.compaction.epoch.v1\0");
        h.update(local.as_bytes());h.update(epoch.as_bytes());h.update(through.to_le_bytes());
        for turn in &turns{
            h.update(turn.turn.to_le_bytes());h.update(turn.start_sha256.as_bytes());
            h.update(turn.terminal_sha256.as_ref().context("Incomplete independent terminal identity")?.as_bytes());
        }
        Ok(FrozenIndependentEpoch{local:local.into(),epoch:epoch.into(),through,turns,sha256:format!("{:x}",h.finalize())})
    }
    fn freeze_scoped_turns(&self,local:&str,epochs:&[(String,TranscriptScope)],strict_complete:bool,
        mut inspect:impl FnMut(&TranscriptRecord)->Result<()>)->Result<Vec<FrozenTranscriptTurn>>{
        ensure!(valid_id(local)&&epochs.len()<=1024&&epochs.iter().all(|(epoch,scope)|uuid(epoch)&&scope.validate().is_ok()),"Invalid exact transcript selection");
        private_dir(&self.root,false,true)?;
        let mut rows=Vec::new();let mut bytes=0u64;let mut visited=0usize;
        let mut seen=std::collections::BTreeSet::new();
        for(epoch,scope)in epochs{
            ensure!(seen.insert(epoch),"Duplicate Coordinator epoch");
            let path=self.root.join(epoch);
            match fs::symlink_metadata(&path){
                Err(e)if e.kind()==std::io::ErrorKind::NotFound=>continue,
                Err(e)=>return Err(e.into()),Ok(_)=>{}
            }
            let dir=self.epoch_dir(epoch,false)?;
            let mut turns=std::collections::BTreeSet::new();
            let mut ends=std::collections::BTreeSet::new();
            for file in fs::read_dir(&dir)?{
                visited+=1;ensure!(visited<=MAX_ENTRIES,"Coordinator archive entry budget");
                let file=file?;let name=file.file_name().to_string_lossy().into_owned();
                if strict_complete&&name.ends_with(".end.json"){
                    let n=name.strip_suffix(".end.json").and_then(|n|n.parse::<u64>().ok()).context("Invalid independent terminal identity")?;
                    ensure!(n>0&&name==format!("{n}.end.json")&&ends.insert(n)&&ends.len()<=1024,"Invalid independent terminal identity");
                    continue;
                }
                let Some(n)=name.strip_suffix(".start.json").and_then(|n|n.parse::<u64>().ok())else{
                    ensure!(!strict_complete||!name.ends_with(".start.json"),"Invalid independent turn identity");continue
                };
                ensure!(n>0&&name==format!("{n}.start.json")&&turns.insert(n),"Invalid Coordinator turn identity");
                ensure!(rows.len()+turns.len()<=1024,"Coordinator archive turn budget");
            }
            if strict_complete{ensure!(turns==ends,"Independent archive start/terminal prefix differs");}
            for turn in turns{
                for name in [format!("{turn}.start.json"),format!("{turn}.end.json")]{
                    match fs::symlink_metadata(dir.join(name)){
                        Ok(m)=>{check_file(&m)?;bytes=bytes.checked_add(m.len()).context("Coordinator archive scan overflow")?;},
                        Err(e)if e.kind()==std::io::ErrorKind::NotFound=>{},
                        Err(e)=>return Err(e.into()),
                    }
                    ensure!(bytes<=MAX_SCAN,"Coordinator archive byte budget");
                }
                let r=self.read(epoch,turn)?;
                ensure!(r.start.local_id==local && &r.start.scope==scope,"Exact transcript scope mismatch");
                inspect(&r)?;
                rows.push(FrozenTranscriptTurn::from_record(&r)?);
            }
        }
        Ok(rows)
    }
    pub fn read_frozen_coordinator_turn(&self,frozen:&FrozenTranscriptTurn)->Result<TranscriptRecord>{
        self.read_frozen_turn(frozen)
    }
    pub fn read_frozen_turn(&self,frozen:&FrozenTranscriptTurn)->Result<TranscriptRecord>{
        let record=self.read(&frozen.epoch,frozen.turn)?;
        ensure!(&FrozenTranscriptTurn::from_record(&record)?==frozen,"Coordinator transcript changed; refresh history");
        Ok(record)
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
    /// One bounded read-only scan for the scheduler's already verified
    /// attempt identities. Never silently return a newest-only subset for
    /// totals. Legacy files have no SQL index; exceed the archive budget =>
    /// unavailable, rather than a plausible-looking incomplete total.
    pub fn summaries_for_attempts(&self,project_id:&str,attempts:&std::collections::BTreeMap<String,String>)->Result<Vec<TranscriptSummary>>{
        ensure!(valid_id(project_id)&&attempts.len()<=4096&&attempts.iter().all(|(run,task)|uuid(run)&&valid_id(task)), "Invalid telemetry attempt scope");
        if attempts.is_empty(){return Ok(vec![]);}
        let mut count=0usize;
        let rows=self.summaries(1024,|s|{
            let matched=s.scope.project_id.as_deref()==Some(project_id)&&
                s.scope.task_attempt_id.as_deref()==Some(s.local_id.as_str())&&
                attempts.get(&s.local_id).is_some_and(|task|Some(task.as_str())==s.scope.task_id.as_deref());
            if matched{count+=1;}
            matched
        })?;
        ensure!(count==rows.len(),"Attempt transcript aggregation exceeds archive budget");
        Ok(rows)
    }
    pub fn list_attempt(&self,project_id:&str,task_id:&str,attempt_id:&str,limit:usize)->Result<Vec<TranscriptSummary>>{
        ensure!(valid_id(project_id)&&valid_id(task_id)&&uuid(attempt_id),"invalid transcript attempt");
        self.summaries(limit,|s|s.scope.project_id.as_deref()==Some(project_id)&&s.scope.task_id.as_deref()==Some(task_id)&&s.scope.task_attempt_id.as_deref()==Some(attempt_id))
    }
    pub fn list_task(&self,project_id:&str,task_id:&str,limit:usize)->Result<Vec<TranscriptSummary>>{
        ensure!(valid_id(project_id)&&valid_id(task_id),"invalid transcript task");
        self.summaries(limit,|s|s.scope.project_id.as_deref()==Some(project_id)&&s.scope.task_id.as_deref()==Some(task_id))
    }
    /// Refuses truncation; an empty archive is distinguishable from a failed scan.
    pub fn export_project_exact(&self,project_id:&str)->Result<Vec<TranscriptRecord>>{
        ensure!(valid_id(project_id),"invalid transcript project");
        let mut count=0usize;
        let summaries=self.summaries(1024,|s|{let yes=s.scope.project_id.as_deref()==Some(project_id);if yes{count+=1;}yes})?;
        ensure!(summaries.len()==count,"research transcript export exceeds limit");
        let mut out=Vec::new();let mut bytes=0usize;
        for summary in summaries{
            let r=self.read(&summary.session_epoch,summary.turn)?;
            ensure!(r.summary()==summary,"transcript archive changed");
            bytes+=r.start.user_text.len()+r.terminal.as_ref().map_or(0,|x|x.assistant_text.len());
            ensure!(bytes<=128*1024*1024,"research transcript byte budget");out.push(r);
        }
        Ok(out)
    }
    pub fn check_archived_record(project_id:&str,r:&TranscriptRecord)->Result<()>{
        validate_start(&r.start)?;
        ensure!(r.start.scope.project_id.as_deref()==Some(project_id),"wrong transcript project");
        if let Some(t)=&r.terminal{ensure!(t.start_sha256==hash(&serde_json::to_vec(&r.start)?)&&t.assistant_text.len()<=MAX_OUTPUT&&t.telemetry_id.as_deref().is_none_or(uuid),"invalid transcript terminal");}
        Ok(())
    }
    /// Exact immutable historical records. Never resumes or creates a live ACP session.
    pub fn restore_archived_record(&self,project_id:&str,r:&TranscriptRecord,apply:bool)->Result<()>{
        Self::check_archived_record(project_id,r)?;
        let path=self.root.join(&r.start.session_epoch);
        if path.try_exists()?{
            self.epoch_dir(&r.start.session_epoch,false)?;
            // Every existing start in the epoch must belong to the same study;
            // avoid turning a foreign epoch into mixed ownership.
            for e in fs::read_dir(&path)?{
                let e=e?;
                if e.file_name().to_string_lossy().ends_with(".start.json"){
                    let old:TranscriptStart=read(&e.path())?;
                    ensure!(old.scope.project_id.as_deref()==Some(project_id)&&old.local_id==r.start.local_id,"foreign transcript epoch");
                }
            }
            if path.join(format!("{}.start.json",r.start.turn)).try_exists()?{
                let old=self.read(&r.start.session_epoch,r.start.turn)?;
                ensure!(serde_json::to_vec(&old.start)?==serde_json::to_vec(&r.start)?
                    &&(old.terminal.is_none()||serde_json::to_vec(&old.terminal)?==serde_json::to_vec(&r.terminal)?),"existing transcript conflicts");
                if apply&&old.terminal.is_none(){if let Some(t)=&r.terminal {publish(&path.join(format!("{}.end.json",r.start.turn)),t)?;}}
                return Ok(())
            }
        }
        ensure!(!path.join(format!("{}.end.json",r.start.turn)).try_exists()?,"orphan transcript terminal conflicts");
        if apply{
            let dir=self.epoch_dir(&r.start.session_epoch,true)?;
            publish(&dir.join(format!("{}.start.json",r.start.turn)),&r.start)?;
            if let Some(t)=&r.terminal{publish(&dir.join(format!("{}.end.json",r.start.turn)),t)?;}
        }Ok(())
    }
    pub fn list_project(&self,project_id:&str,limit:usize)->Result<Vec<TranscriptSummary>>{
        ensure!(valid_id(project_id),"invalid transcript project");
        self.summaries(limit,|s|s.scope.project_id.as_deref()==Some(project_id))
    }
    pub fn list_session(&self,local_id:&str,limit:usize)->Result<Vec<TranscriptSummary>>{
        ensure!(valid_id(local_id),"invalid transcript session");self.summaries(limit,|s|s.local_id==local_id)
    }
    /// Read the next older page of one exact task, newest first. The cursor
    /// must still identify a real start (and any already-final terminal).
    /// A newer concurrent start cannot shift the exclusive keyset boundary.
    pub fn list_task_before(&self,project_id:&str,task_id:&str,limit:usize,before:Option<&TranscriptSummary>)->Result<Vec<TranscriptSummary>>{
        Ok(self.task_page_checked(project_id,task_id,limit,before,false,None)?.rows)
    }
    /// Read later records oldest first, so a burst exceeding one page cannot
    /// silently leave a gap between a loaded history and its live tail.
    pub fn list_task_after(&self,project_id:&str,task_id:&str,limit:usize,after:&TranscriptSummary)->Result<Vec<TranscriptSummary>>{
        Ok(self.task_page_checked(project_id,task_id,limit,Some(after),true,None)?.rows)
    }
    /// GUI uses an exact previously scanned tail prefix to detect wall-clock
    /// regression/same-time insertions. A changed prefix requires an explicit
    /// reload, not an apparently gap-free append that could lose history.
    pub fn task_page_checked(&self,project_id:&str,task_id:&str,limit:usize,cursor:Option<&TranscriptSummary>,later:bool,audit:Option<(&TranscriptSummary,TaskArchiveStamp)>)->Result<TaskArchivePage>{
        ensure!(valid_id(project_id)&&valid_id(task_id)&&(1..=1024).contains(&limit),"invalid task transcript page");
        private_dir(&self.root,false,true)?;
        let in_scope=|s:&TranscriptStart|s.scope.project_id.as_deref()==Some(project_id)&&s.scope.task_id.as_deref()==Some(task_id);
        let key=|s:&TranscriptStart|(s.started_at_unix_ms,s.session_epoch.clone(),s.turn);
        let checked_key=|c:&TranscriptSummary|->Result<(u64,String,u64)>{
            let r=self.read(&c.session_epoch,c.turn)?;
            let actual=r.summary();
            ensure!(in_scope(&r.start)&&r.start.scope.task_attempt_id.as_deref()==Some(r.start.local_id.as_str())
                &&actual.local_id==c.local_id&&actual.scope==c.scope&&actual.started_at_unix_ms==c.started_at_unix_ms
                &&(c.outcome.is_none()||(actual.outcome==c.outcome&&actual.telemetry_id==c.telemetry_id)),
                "task archive cursor identity changed");
            Ok(key(&r.start))
        };
        let boundary=cursor.map(&checked_key).transpose()?;
        let audit_key=audit.as_ref().map(|(c,_)|checked_key(c)).transpose()?;
        let mut prefix=TaskArchiveStamp::default();let mut all=TaskArchiveStamp::default();let mut candidates=0usize;
        let mut selected=std::collections::BTreeMap::new();
        let mut entries=0usize;let mut bytes=0u64;
        // Rank only verified starts. Do not read every earlier multi-MB
        // assistant response just to display a small history page.
        for ep in fs::read_dir(&self.root)?{
            let ep=ep?;entries+=1;ensure!(entries<=MAX_ENTRIES,"transcript scan entry budget");
            let epoch=ep.file_name().to_string_lossy().into_owned();if !uuid(&epoch){continue}
            for f in fs::read_dir(self.epoch_dir(&epoch,false)?)?{
                let f=f?;entries+=1;ensure!(entries<=MAX_ENTRIES,"transcript scan entry budget");
                let name=f.file_name().to_string_lossy().into_owned();
                let Some(turn)=name.strip_suffix(".start.json").and_then(|v|v.parse::<u64>().ok())else{continue};
                let m=fs::symlink_metadata(f.path())?;check_file(&m)?;
                bytes=bytes.checked_add(m.len()).context("task transcript scan overflow")?;
                ensure!(bytes<=MAX_SCAN,"transcript scan byte budget");
                let start:TranscriptStart=read(&f.path())?;validate_start(&start)?;
                ensure!(start.session_epoch==epoch&&start.turn==turn,"transcript identity mismatch");
                if !in_scope(&start){continue}
                ensure!(start.scope.task_attempt_id.as_deref()==Some(start.local_id.as_str()),"task archive attempt identity mismatch");
                let k=key(&start);
                let digest:[u8;32]=Sha256::digest(serde_json::to_vec(&start)?).into();
                all.add(digest);
                if audit_key.as_ref().is_some_and(|b|&k<=b){prefix.add(digest);}
                if boundary.as_ref().is_some_and(|b|if later{&k<=b}else{&k>=b}){continue}
                // Retain only exact immutable start identities, not raw prompts.
                candidates+=1;
                selected.insert(k,digest);
                if selected.len()>limit{if later{selected.pop_last();}else{selected.pop_first();}}
            }
        }
        if audit.as_ref().is_some_and(|(_,expected)|*expected!=prefix){
            return Ok(TaskArchivePage{rows:Vec::new(),more:false,stamp:prefix,archive_changed:true});
        }
        let mut stamp=if later{prefix}else if cursor.is_none(){all}else{prefix};
        let mut out=Vec::with_capacity(selected.len());
        for ((time,epoch,turn),digest) in selected{
            let terminal=self.epoch_dir(&epoch,false)?.join(format!("{turn}.end.json"));
            match fs::symlink_metadata(terminal){Ok(m)=>{check_file(&m)?;bytes=bytes.checked_add(m.len()).context("task transcript scan overflow")?;},Err(e)if e.kind()==std::io::ErrorKind::NotFound=>{},Err(e)=>return Err(e.into())}
            ensure!(bytes<=MAX_SCAN,"transcript scan byte budget");
            let record=self.read(&epoch,turn)?;
            let actual:[u8;32]=Sha256::digest(serde_json::to_vec(&record.start)?).into();
            ensure!(record.start.started_at_unix_ms==time&&actual==digest,"task archive page identity changed");
            if later{stamp.add(digest);}
            out.push(record.summary());
        }
        if !later{out.reverse();}
        Ok(TaskArchivePage{rows:out,more:candidates>limit,stamp,archive_changed:false})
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
    #[test]
    fn independent_capture_rejects_foreign_incomplete_and_stale_epoch()->Result<()>{
        let temp=tempfile::tempdir()?;let store=TurnTranscriptStore::open(temp.path())?;
        let chat=uuid::Uuid::new_v4().to_string();let epoch=uuid::Uuid::new_v4().to_string();
        let guard=crate::execution_result_guard::ResultGuard::default();
        let first=store.begin(chat.clone(),epoch.clone(),1,TranscriptScope::default(),"Visible user message".into())?;
        store.finish(&first,TurnOutcome::Completed,"Visible reply".into(),false,None)?;
        let second=store.begin(chat.clone(),epoch.clone(),2,TranscriptScope::default(),"Second user message".into())?;
        let capture=||store.freeze_independent_bound(&chat,&epoch,2,&guard,&||true);
        assert!(capture().is_err(),"Missing terminal must not be accepted");
        store.finish(&second,TurnOutcome::Cancelled,"Partial visible cancellation".into(),false,None)?;
        let frozen=capture()?;assert_eq!(frozen.turn_count(),2);assert_eq!(frozen.through_turn(),2);
        assert!(frozen==capture()?);
        assert!(store.freeze_independent_bound(&uuid::Uuid::new_v4().to_string(),&epoch,2,&guard,&||true).is_err());
        assert!(store.freeze_independent_bound(&chat,&epoch,3,&guard,&||true).is_err());
        assert!(store.freeze_independent_bound(&chat,&epoch,2,&guard,&||false).is_err());
        assert_eq!(store.read(&epoch,2)?.terminal.unwrap().outcome,TurnOutcome::Cancelled);
        guard.block();assert!(capture().is_err()); // no raw text leaves a blocked boundary
        let safe=crate::execution_result_guard::ResultGuard::default();
        let another=uuid::Uuid::new_v4().to_string();
        let scope=TranscriptScope{project_id:Some(uuid::Uuid::new_v4().to_string()),project_revision:Some(1),..Default::default()};
        for n in 1..=2{
            let start=store.begin(chat.clone(),another.clone(),n,scope.clone(),"Other project text".into())?;
            store.finish(&start,TurnOutcome::Completed,"Other project reply".into(),false,None)?;
        }
        assert!(store.freeze_independent_bound(&chat,&another,2,&safe,&||true).is_err());
        let missing=uuid::Uuid::new_v4().to_string();
        let start=store.begin(chat.clone(),missing.clone(),2,TranscriptScope::default(),"Restored suffix".into())?;
        store.finish(&start,TurnOutcome::Completed,"No prefix".into(),false,None)?;
        assert!(store.freeze_independent_bound(&chat,&missing,2,&safe,&||true).is_err());
        let truncated=uuid::Uuid::new_v4().to_string();
        for n in 1..=2{
            let start=store.begin(chat.clone(),truncated.clone(),n,TranscriptScope::default(),"Original text".into())?;
            store.finish(&start,TurnOutcome::Completed,"Visible answer".into(),n==2,None)?;
        }
        assert!(store.freeze_independent_bound(&chat,&truncated,2,&safe,&||true).is_err());
        let third=store.begin(chat.clone(),epoch.clone(),3,TranscriptScope::default(),"New epoch turn".into())?;
        store.finish(&third,TurnOutcome::Completed,"New visible reply".into(),false,None)?;
        assert!(store.freeze_independent_bound(&chat,&epoch,2,&safe,&||true).is_err());
        assert_ne!(frozen.sha256(),store.freeze_independent_bound(&chat,&epoch,3,&safe,&||true)?.sha256());
        let synthetic=store.epoch_dir(&epoch,false)?;
        fs::copy(synthetic.join("3.end.json"),synthetic.join("4.end.json"))?;
        assert!(store.freeze_independent_bound(&chat,&epoch,3,&safe,&||true).is_err(),"Orphan terminal cannot be silently ignored");
        // Original immutable visible history remains readable; no rewrite.
        assert_eq!(store.read(&epoch,1)?.terminal.unwrap().assistant_text,"Visible reply");
        Ok(())
    }
    #[test]
    fn exact_coordinator_epoch_freeze_binds_terminal_and_project()->Result<()>{
        let temp=tempfile::tempdir()?;
        let store=TurnTranscriptStore::open(temp.path())?;
        let main=uuid::Uuid::new_v4().to_string();let project=uuid::Uuid::new_v4().to_string();let epoch=uuid::Uuid::new_v4().to_string();
        let scope=TranscriptScope{project_id:Some(project.clone()),project_revision:Some(2),..Default::default()};
        let start=store.begin(main.clone(),epoch.clone(),1,scope,"Owner-visible request".into())?;
        let freeze=||store.freeze_coordinator_turns(&main,&project,&[(epoch.clone(),2)]);
        let initial=freeze()?;
        assert_eq!(initial.len(),1);assert!(store.read_frozen_coordinator_turn(&initial[0])?.terminal.is_none());
        let answer="研究𐀀".repeat(2000);
        store.finish(&start,TurnOutcome::Completed,answer.clone(),false,None)?;
        assert!(store.read_frozen_coordinator_turn(&initial[0]).is_err());
        let exact=freeze()?;
        assert_eq!(store.read_frozen_coordinator_turn(&exact[0])?.terminal.unwrap().assistant_text,answer);
        assert!(store.freeze_coordinator_turns(&main,&project,&[(epoch.clone(),3)]).is_err());
        assert!(store.freeze_coordinator_turns(&uuid::Uuid::new_v4().to_string(),&project,&[(epoch.clone(),2)]).is_err());
        assert!(store.freeze_coordinator_turns(&main,&project,&[(epoch.clone(),2),(epoch,2)]).is_err());
        Ok(())
    }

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
    fn task_cursor_pages_more_than_32_real_records_across_attempts_and_tail_growth(){
        let dir=tempfile::tempdir().unwrap();let store=TurnTranscriptStore::open(dir.path()).unwrap();
        let mut expected=std::collections::BTreeSet::new();
        for attempt in 0..2{
            let local=uuid::Uuid::new_v4().to_string();let epoch=uuid::Uuid::new_v4().to_string();
            let scope=TranscriptScope{project_id:Some("p".into()),project_revision:Some(attempt+1),task_id:Some("t".into()),task_attempt_id:Some(local.clone())};
            for turn in 1..=20{
                let start=store.begin(local.clone(),epoch.clone(),turn,scope.clone(),format!("Attempt {attempt} turn {turn}")).unwrap();
                store.finish(&start,if turn%2==0{TurnOutcome::Completed}else{TurnOutcome::Cancelled},format!("Response {turn}"),false,None).unwrap();
                expected.insert((epoch.clone(),turn));
            }
        }
        let wrong=uuid::Uuid::new_v4().to_string();
        store.begin(wrong.clone(),uuid::Uuid::new_v4().to_string(),1,TranscriptScope{project_id:Some("p".into()),project_revision:Some(1),task_id:Some("other".into()),task_attempt_id:Some(wrong)},"Different task".into()).unwrap();
        let first=store.list_task_before("p","t",32,None).unwrap();assert_eq!(first.len(),32);
        let boundary=first.last().unwrap().clone();let tail=first.first().unwrap().clone();
        std::thread::sleep(std::time::Duration::from_millis(2));
        let local=uuid::Uuid::new_v4().to_string();let epoch=uuid::Uuid::new_v4().to_string();
        let scope=TranscriptScope{project_id:Some("p".into()),project_revision:Some(3),task_id:Some("t".into()),task_attempt_id:Some(local.clone())};
        let new=store.begin(local,epoch.clone(),1,scope,"Live next attempt".into()).unwrap();
        let second=store.list_task_before("p","t",32,Some(&boundary)).unwrap();assert_eq!(second.len(),8);
        let all=first.iter().chain(second.iter()).map(|r|(r.session_epoch.clone(),r.turn)).collect::<std::collections::BTreeSet<_>>();
        assert_eq!(all,expected);assert_eq!(first.len()+second.len(),all.len());
        let tail_rows=store.list_task_after("p","t",32,&tail).unwrap();assert_eq!(tail_rows.len(),1);assert_eq!(tail_rows[0].session_epoch,epoch);
        assert!(tail_rows[0].outcome.is_none());
        store.finish(&new,TurnOutcome::Failed,"actual failure".into(),false,None).unwrap();
        assert!(store.list_task_after("p","t",32,&tail_rows[0]).unwrap().is_empty());
        assert!(store.list_task_before("p","other",32,Some(&boundary)).is_err());
        let mut forged=boundary.clone();forged.scope.task_attempt_id=Some(uuid::Uuid::new_v4().to_string());
        assert!(store.list_task_before("p","t",32,Some(&forged)).is_err());
        drop(store);let store=TurnTranscriptStore::open(dir.path()).unwrap();
        assert_eq!(store.list_task_before("p","t",32,None).unwrap()[0].outcome,Some(TurnOutcome::Failed));
        let corrupt=store.root.join(&boundary.session_epoch).join(format!("{}.end.json",boundary.turn));
        fs::write(corrupt,b"broken receipt").unwrap();
        assert!(store.list_task_before("p","t",32,Some(&boundary)).is_err());
    }

    #[test]
    fn task_prefix_audit_detects_backdated_start_in_already_loaded_range(){
        let dir=tempfile::tempdir().unwrap();let store=TurnTranscriptStore::open(dir.path()).unwrap();
        let local=uuid::Uuid::new_v4().to_string();let epoch=uuid::Uuid::new_v4().to_string();
        let scope=TranscriptScope{project_id:Some("p".into()),project_revision:Some(1),task_id:Some("t".into()),task_attempt_id:Some(local.clone())};
        let start=store.begin(local.clone(),epoch.clone(),1,scope.clone(),"first".into()).unwrap();
        let snapshot=store.task_page_checked("p","t",32,None,false,None).unwrap();
        assert!(!snapshot.archive_changed);let tail=snapshot.rows[0].clone();
        // Explicit fixture of system wall-clock rollback, published with the
        // same validated immutable format, never rewrite a previous start.
        let earlier=TranscriptStart{local_id:local,session_epoch:epoch.clone(),turn:2,scope,
            started_at_unix_ms:start.started_at_unix_ms.saturating_sub(1),user_text:"backdated".into()};
        validate_start(&earlier).unwrap();
        publish(&store.epoch_dir(&epoch,false).unwrap().join("2.start.json"),&earlier).unwrap();
        let checked=store.task_page_checked("p","t",32,Some(&tail),true,Some((&tail,snapshot.stamp))).unwrap();
        assert!(checked.archive_changed&&checked.rows.is_empty());
        let refreshed=store.task_page_checked("p","t",32,None,false,None).unwrap();
        assert_eq!(refreshed.rows.len(),2);assert_eq!(refreshed.rows[1].turn,2);
        let checked=store.task_page_checked("p","t",32,Some(&refreshed.rows[0]),true,Some((&refreshed.rows[0],refreshed.stamp))).unwrap();
        assert!(!checked.archive_changed&&checked.rows.is_empty());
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
