//! Host-side, session-private projection of observed environment facts. This is not a
//! tool endpoint. Callers establish group membership and authorized filesystem scope
//! before observation. Raw process environments, model profiles and commands are not inputs.
//! The runtime owns one instance per conversation: replay after process loss is safer than
//! silently acknowledging a prompt whose transport receipt was lost. The durable task and
//! execution stores remain authoritative; this projection does not duplicate their journals.
//! File entries are the latest known state per (task,path), not an audit of every write.
//! Background entries retain the ordered tail and signal gaps explicitly.
use anyhow::{bail, ensure, Result};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use uuid::Uuid;

// Containing both bounded tails, even with maximally JSON-escaped values, must fit
// inside one frame. Refuse excess observations instead of advancing past unsent data.
const MAX_ENTITIES: usize = 32;
// Four fixed metadata channels reserve space in the unchanged 36 KiB wire budget.
const HOST_METADATA_ENTITIES:usize=24;
const MAX_EVENTS: usize = 20;
const MAX_JOBS: usize = 16;
const MAX_BYTES: usize = 36 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EnvScope { pub group: Uuid, pub task: Uuid, pub epoch: Uuid }
impl EnvScope {
    pub fn new(group: Uuid, task: Uuid, epoch: Uuid) -> Self { Self { group, task, epoch } }
    fn valid(&self)->bool { !self.group.is_nil() && !self.task.is_nil() && !self.epoch.is_nil() }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum SourceKind { Clock, Shell, Usage, FileChange, BackgroundExec, PeerTask, MissingLiterature, Resources, PythonEnvironment, NativeToolchains, CleanupAdvice }
impl SourceKind{
    fn metadata_source(self)->Option<(&'static str,usize)>{
        match self{
            Self::Resources=>Some(("resources",2048)),
            Self::PythonEnvironment=>Some(("python_environment",3072)),
            Self::NativeToolchains=>Some(("toolchains",3072)),
            Self::CleanupAdvice=>Some(("cleanup_advice",1024)),
            _=>None
        }
    }
}
/// Host-mediated bounded typed metadata. Never constructed from an Agent
/// input or a raw process environment. Fields are private to enforce the
/// additional transport redaction and capacity limits even for host producers.
#[derive(Clone,Debug)]
pub struct HostMetadata{kind:SourceKind,projection:Value}
impl HostMetadata{
    pub(crate) fn checked(kind:SourceKind,mut projection:Value)->Result<Self>{
        let (source,limit)=kind.metadata_source().ok_or_else(||anyhow::anyhow!("not a host metadata source"))?;
        let object=projection.as_object_mut().ok_or_else(||anyhow::anyhow!("metadata must be an object"))?;
        object.insert("source".into(),json!(source));
        fn check(v:&Value,depth:u8,kind:SourceKind)->bool{
            if depth>12{return false}
            match v{
                Value::String(s)=>{
                    if kind==SourceKind::PythonEnvironment && matches!(s.as_str(),"/usr/bin"|"/usr/bin/python3"){return true}
                    let lower=s.to_ascii_lowercase();
                    s.len()<=512&&!s.chars().any(char::is_control)&&!s.starts_with(['/','~'])&&!s.contains('\\')
                        &&!["file://","/home/","/users/","/workspace/","/tmp/","/root/","/mnt/","bearer ","api_key=","access_token="].iter().any(|p|lower.contains(p))
                        &&!s.as_bytes().windows(3).any(|w|w[0].is_ascii_alphabetic()&&w[1]==b':'&&w[2]==b'/')
                },
                Value::Array(rows)=>rows.len()<=32&&rows.iter().all(|row|check(row,depth+1,kind)),
                Value::Object(rows)=>rows.len()<=32&&rows.iter().all(|(k,v)|k.len()<=64&&check(&Value::String(k.clone()),depth+1,kind)&&check(v,depth+1,kind)),
                _=>true
            }
        }
        ensure!(check(&projection,0,kind)&&serde_json::to_vec(&projection)?.len()<=limit,"host metadata projection exceeded privacy or byte budget");
        Ok(Self{kind,projection})
    }
    pub(crate) fn unavailable(kind:SourceKind,state:&str)->Self{
        Self::checked(kind,json!({"status":state})).expect("fixed bounded host metadata")
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DisplayMode { Continuous, Delta }

#[derive(Clone, Debug)]
pub enum Observation {
    Clock { unix_seconds: i64 },
    HostMetadata { group:Uuid,metadata:HostMetadata },
    MissingLiterature { group:Uuid, summary:crate::missing_literature_context::MissingLiteratureContext },
    Shell { name: String },
    Usage { context_used: Option<u64>, context_limit: Option<u64>, read: Option<u64>,
            write: Option<u64>, cache_read: Option<u64>, cache_write: Option<u64> },
    FileChange { group: Uuid, task: Uuid, path: String, operation: String },
    /// Preferred where the host has a durable change receipt. Separate writes to one path
    /// are observable even if both operations have the same label.
    FileChangeAt { group: Uuid, task: Uuid, path: String, operation: String, revision:u64 },
    /// An authorized, display-safe execution message, NOT raw stdout/stderr or an argv.
    BackgroundExec { job: Uuid, offset: u64, message: String },
    PeerTask { group: Uuid, task: Uuid, status: String },
    /// Bounded, untrusted task display title from the authorized scheduler projection.
    PeerTaskNamed { group: Uuid, task: Uuid, title: String, status: String },
}

#[derive(Clone, Debug)]
pub struct EnvFrame { token: Uuid, through: u64, text: String, full: bool, missing_snapshot:Option<Value> }
impl EnvFrame {
    pub fn text(&self) -> &str { &self.text }
    pub fn is_full(&self) -> bool { self.full }
}

#[derive(Debug)]
pub struct EnvManager {
    scope: EnvScope,
    modes: BTreeMap<SourceKind, DisplayMode>,
    latest: BTreeMap<(SourceKind, String), (u64, Value)>,
    events: VecDeque<(u64, Value)>,
    offsets: BTreeMap<Uuid, (u64, String)>,
    evicted_through: u64,
    // A single monotonic peer projection reset covers any number of removed
    // siblings without buffering unbounded task IDs or stale private titles.
    peer_reset:Option<u64>,
    seq: u64, ack: u64, full: bool, pending: Option<EnvFrame>, ack_missing:Option<Value>,
}
impl EnvManager {
    pub fn new(scope: EnvScope) -> Self {
        Self {scope, modes: Default::default(), latest: Default::default(), events: Default::default(),
            offsets: Default::default(), evicted_through: 0, peer_reset:None, seq: 0, ack: 0, full: true, pending: None, ack_missing:None}
    }
    pub fn scope(&self) -> &EnvScope { &self.scope }
    #[cfg(test)]
    pub(crate) fn test_peer_projection(&self)->Vec<Value>{
        self.latest.iter().filter(|((kind,_),_)|*kind==SourceKind::PeerTask).map(|(_,(_,row))|row.clone()).collect()
    }
    /// Host settings may inspect modes; registration changes never invalidate a frame
    /// that might already be at the transport boundary.
    pub fn registrations(&self) -> impl Iterator<Item=(SourceKind,DisplayMode)> + '_ {
        self.modes.iter().map(|(kind,mode)| (*kind,*mode))
    }
    pub fn register(&mut self, kind: SourceKind, mode: DisplayMode) -> Result<()> {
        if self.modes.get(&kind) == Some(&mode) {return Ok(())}
        ensure!(self.pending.is_none(), "await or cancel pending delivery before changing registration");
        if kind.metadata_source().is_some(){ensure!(self.latest.len()<HOST_METADATA_ENTITIES,"host metadata source capacity");}
        self.modes.insert(kind,mode); Ok(())
    }
    pub fn unregister(&mut self, kind: SourceKind) -> Result<()> {
        if !self.modes.contains_key(&kind){return Ok(())}
        ensure!(self.pending.is_none(), "await or cancel pending delivery before disabling source");
        self.modes.remove(&kind);
        self.latest.retain(|(k,_),_| *k != kind);
        if kind == SourceKind::MissingLiterature {self.ack_missing=None;}
        if kind == SourceKind::PeerTask {self.peer_reset=None;}
        if kind == SourceKind::BackgroundExec {
            self.events.clear(); self.offsets.clear(); self.evicted_through = 0;
        }
        Ok(())
    }
    /// Withdraw an unsent/definitively failed transport frame before changing source policy.
    /// Do not call this for an in-flight send of unknown outcome.
    pub fn cancel_unsent(&mut self, frame:&EnvFrame) -> Result<()> {
        ensure!(self.pending.as_ref().is_some_and(|p| p.token == frame.token), "stale environment frame");
        self.pending=None; Ok(())
    }
    pub fn observe(&mut self, scope: &EnvScope, observation: Observation) -> Result<()> {
        ensure!(scope.valid() && &self.scope == scope, "environment scope mismatch");
        let (kind,id,data) = match observation {
            Observation::Clock{unix_seconds} => (SourceKind::Clock, String::new(), json!({"source":"clock","unix_seconds":unix_seconds})),
            Observation::HostMetadata{group,metadata}=>{
                ensure!(group==scope.group,"foreign host observation");
                (metadata.kind,String::new(),metadata.projection)
            },
            Observation::MissingLiterature{group,summary}=>{
                ensure!(group==scope.group,"foreign literature observation");
                (SourceKind::MissingLiterature,String::new(),summary.projection()?)
            },
            Observation::Shell{name} => {
                ensure!(name.len() <= 48 && !name.is_empty() && name.as_bytes()[0].is_ascii_alphanumeric() &&
                    name.bytes().all(|c|c.is_ascii_alphanumeric() || b"._-".contains(&c)), "expected shell basename");
                (SourceKind::Shell, String::new(), json!({"source":"shell","name":name}))
            },
            Observation::Usage{context_used,context_limit,read,write,cache_read,cache_write} => {
                let mut data = json!({"source":"usage"});
                for (key,v) in [("context_used",context_used),("context_limit",context_limit),("read",read),("write",write),("cache_read",cache_read),("cache_write",cache_write)] {
                    if let Some(v)=v { data[key]=json!(v); }
                }
                // A blank observation clears stale usage instead of inventing a zero.
                (SourceKind::Usage, String::new(), data)
            },
            ob @ (Observation::FileChange{..} | Observation::FileChangeAt{..}) => {
                let (group,task,path,operation,revision)=match ob {
                    Observation::FileChange{group,task,path,operation} => (group,task,path,operation,None),
                    Observation::FileChangeAt{group,task,path,operation,revision} => (group,task,path,operation,Some(revision)),
                    _=>unreachable!()
                };
                ensure!(group == scope.group && !task.is_nil(), "foreign task change");
                ensure!(safe_relative(&path), "workspace-relative path required");
                ensure!(matches!(operation.as_str(),"created"|"modified"|"deleted"|"renamed"|"added"|"updated"|"removed"|"write"|"delete"|"restore"),"unknown change kind");
                let key=format!("{task}:{path}");
                let mut data=json!({"source":"file_change","task":task.to_string(),"path":path,"operation":operation});
                if let Some(rev)=revision { data["revision"]=json!(rev); }
                if let Some((_,previous))=self.latest.get(&(SourceKind::FileChange,key.clone())) {
                    if let Some(prev)=previous["revision"].as_u64() {
                        if revision.is_some_and(|r| r < prev){return Ok(())}
                        ensure!(revision.is_some() && (revision != Some(prev) || data==*previous),"conflicting file receipt");
                    }
                }
                (SourceKind::FileChange, key, data)
            },
            ob @ (Observation::PeerTask{..}|Observation::PeerTaskNamed{..}) => {
                let (group,task,status,title)=match ob {
                    Observation::PeerTask{group,task,status}=>(group,task,status,None),
                    Observation::PeerTaskNamed{group,task,status,title}=>(group,task,status,Some(title)),
                    _=>unreachable!()
                };
                ensure!(group==scope.group && !task.is_nil() && task!=scope.task,"not a peer in this research group");
                ensure!(matches!(status.as_str(),"pending"|"claimed"|"running"|"succeeded"|"failed"|"cancelled"|"interrupted"|"invalidated"|"waiting"|"completed"|"blocked"|"skipped"),"unknown task state");
                let mut data=json!({"source":"peer_task","task":task.to_string(),"status":status});
                if let Some(title)=title {
                    ensure!(title.chars().count() <= 128 && !title.chars().any(char::is_control),
                        "invalid peer display title");
                    // Titles are untrusted display data, not filesystem references. Omit
                    // path-like text rather than distributing a host path between actors.
                    if !title.trim().is_empty() && !title.contains(['/', '\\']) {
                        data["title"]=json!(title);
                    }
                }
                (SourceKind::PeerTask, task.to_string(), data)
            },
            Observation::BackgroundExec{job,offset,message} => {
                ensure!(self.modes.contains_key(&SourceKind::BackgroundExec),"source not registered");
                ensure!(!job.is_nil() && safe_message(&message),"invalid background job message");
                if let Some((last,old))=self.offsets.get(&job) {
                    // A producer may replay its old tail after reconnect; do not emit it again.
                    if offset < *last || (offset == *last && *old == message) {return Ok(())}
                    ensure!(offset > *last,"conflicting message at same background offset");
                } else { ensure!(self.offsets.len()<MAX_JOBS,"background job capacity reached"); }
                let seq=self.bump()?;
                let row=json!({"source":"background_exec","job":job.to_string(),"offset":offset,"message":message});
                self.offsets.insert(job,(offset,message));
                if self.events.len()==MAX_EVENTS {
                    if let Some((lost,_))=self.events.pop_front(){self.evicted_through=lost;}
                }
                self.events.push_back((seq,row));
                return Ok(())
            }
        };
        ensure!(self.modes.contains_key(&kind),"source not registered");
        let key=(kind,id);
        if let Some((_,old))=self.latest.get(&key) {if *old==data {return Ok(())}}
        else {let cap=if self.modes.keys().any(|k|k.metadata_source().is_some()){HOST_METADATA_ENTITIES}else{MAX_ENTITIES};ensure!(self.latest.len()<cap,"environment entity capacity reached");}
        let seq=self.bump()?;
        self.latest.insert(key,(seq,data));
        Ok(())
    }
    /// Reconcile membership against the sole host-owned schedule projection.
    /// On membership removal, refresh only the bounded current peer subset
    /// once; never retain old siblings' display data in the next full frame.
    pub(crate) fn retain_peers(&mut self,scope:&EnvScope,visible:&BTreeSet<Uuid>)->Result<()>{
        ensure!(scope.valid()&&scope==&self.scope&&self.modes.contains_key(&SourceKind::PeerTask)
            &&visible.iter().all(|id|!id.is_nil()&&*id!=scope.task),"invalid peer membership projection");
        let visible=visible.iter().map(ToString::to_string).collect::<BTreeSet<_>>();
        if self.latest.keys().any(|(kind,id)|*kind==SourceKind::PeerTask&&!visible.contains(id)){
            let seq=self.bump()?;
            self.latest.retain(|(kind,id),_|*kind!=SourceKind::PeerTask||visible.contains(id));
            self.peer_reset=Some(seq);
        }
        Ok(())
    }
    fn bump(&mut self)->Result<u64>{self.seq=self.seq.checked_add(1).ok_or_else(|| anyhow::anyhow!("environment sequence exhausted"))?;Ok(self.seq)}
    /// Freeze a frame. A retry returns identical bytes until acknowledged. Later observations are
    /// not swallowed by an acknowledgement of the earlier watermark.
    pub fn prepare(&mut self)->Result<EnvFrame>{
        ensure!(self.scope.valid(),"invalid environment scope");
        if let Some(p)=&self.pending{return Ok(p.clone())}
        let mut rows=Vec::new();let mut missing_snapshot=None;
        let reset_peers=!self.full&&self.peer_reset.is_some_and(|seq|seq>self.ack);
        if reset_peers{
            rows.push(json!({"source":"peer_task_reset","semantics":"replace previous peer_task projection with current peer_task rows; absence is not deletion"}));
        }
        for ((k,_),(seq,row)) in &self.latest {
            if *k==SourceKind::MissingLiterature{
                missing_snapshot=Some(row.clone());
                if self.full || self.modes.get(k)==Some(&DisplayMode::Continuous){
                    rows.push(row.clone());
                }else if *seq>self.ack{
                    rows.push(missing_delta(self.ack_missing.as_ref(),row)?);
                }
            }else if self.full || *seq>self.ack || self.modes.get(k)==Some(&DisplayMode::Continuous)
                ||(*k==SourceKind::PeerTask&&reset_peers){rows.push(row.clone());}
        }
        let event_full=self.full || self.modes.get(&SourceKind::BackgroundExec)==Some(&DisplayMode::Continuous);
        for (seq,row) in &self.events {if event_full || *seq>self.ack {rows.push(row.clone());}}
        let gap=self.evicted_through>0 && (event_full || self.evicted_through>self.ack);
        let text=if rows.is_empty() && !gap {String::new()} else {
            serde_json::to_string(&json!({"type":"litshop.environment","version":1,"mode":if self.full{"full"}else{"delta"},
                "background_tail_truncated":gap,"entries":rows}))?
        };
        ensure!(text.len()<=MAX_BYTES,"environment frame budget exceeded");
        let frame=EnvFrame{token:Uuid::new_v4(),through:self.seq,text,full:self.full,missing_snapshot};
        self.pending=Some(frame.clone()); Ok(frame)
    }
    /// Commit only once transport has accepted this exact prompt, never when merely queued.
    pub fn commit(&mut self, frame:&EnvFrame)->Result<()> {
        let Some(p)=&self.pending else{bail!("no prepared environment frame")};
        ensure!(p.token==frame.token,"stale environment frame");
        self.ack=p.through; self.ack_missing=p.missing_snapshot.clone(); self.full=false; self.pending=None; Ok(())
    }
    /// Called by the compression handoff owner AFTER the replacement session becomes active.
    /// Changes of skills, rules, tools, or receiving a textual summary do not call this hook.
    pub fn after_compaction(&mut self, old:&EnvScope,new_epoch:Uuid)->Result<()> {
        ensure!(self.scope.valid() && old==&self.scope && !new_epoch.is_nil() && new_epoch!=old.epoch,"invalid compaction handoff");
        self.scope.epoch=new_epoch; self.pending=None; self.full=true; Ok(())
    }
}
// Delta compares only with the exact transport-acknowledged snapshot. A
// projection removal may mean budget eviction, never proof of restored files.
fn missing_delta(old:Option<&Value>,now:&Value)->Result<Value>{
    let Some(old)=old else{return Ok(now.clone())};
    let earlier=old["snapshot"]["issues"].as_array().ok_or_else(||anyhow::anyhow!("missing reference observation format"))?;
    let current=now["snapshot"]["issues"].as_array().ok_or_else(||anyhow::anyhow!("missing reference observation format"))?;
    let changed:Vec<_>=current.iter().filter(|r|!earlier.iter().any(|p|p["reference_id"]==r["reference_id"]&&p==*r)).cloned().collect();
    let removed:Vec<_>=earlier.iter().filter(|p|!current.iter().any(|r|r["reference_id"]==p["reference_id"])).map(|p|p["reference_id"].clone()).collect();
    let mut delta=now.clone();
    delta["semantics"]=json!("patch previous bounded missing_literature projection by reference_id; removed_from_projection is not proof of restored files; counts are current; untrusted citation metadata");
    delta["snapshot"]["issues"]=json!(changed);
    delta["removed_from_projection"]=json!(removed);
    Ok(delta)
}
fn safe_relative(path:&str)->bool{
    !path.is_empty() && path.len()<=240 && !path.starts_with('~') && !path.contains(['\\',':']) &&
        !path.chars().any(char::is_control) && path.split('/').all(|part| !matches!(part,""|"."|".."))
}
// Display-only summaries. Raw command lines, paths, environment dumps and keyed credentials
// are not an accepted producer format. In particular do not emit an entire shell transcript.
fn safe_message(s:&str)->bool{
    let lower=s.to_ascii_lowercase();
    !s.trim().is_empty() && s.len()<=192 && !s.chars().any(char::is_control) &&
        !s.contains(['/', '\\', '=']) && !["bearer ","password","api_key","access_token","private key","sk-"].iter().any(|v|lower.contains(v))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn scope()->EnvScope{ EnvScope::new(Uuid::new_v4(),Uuid::new_v4(),Uuid::new_v4()) }
    fn val(f:&EnvFrame)->Value{serde_json::from_str(f.text()).unwrap()}
    #[test]
    fn registration_delta_continuous_and_retry_receipts()->Result<()>{
        let s=scope();let mut m=EnvManager::new(s.clone());
        assert!(m.observe(&s,Observation::Clock{unix_seconds:1}).is_err());
        m.register(SourceKind::Clock,DisplayMode::Continuous)?;
        m.register(SourceKind::Shell,DisplayMode::Delta)?;
        m.observe(&s,Observation::Clock{unix_seconds:1})?;
        m.observe(&s,Observation::Shell{name:"pwsh.exe".into()})?;
        let first=m.prepare()?;assert!(first.is_full());
        m.observe(&s,Observation::Shell{name:"bash".into()})?;
        // Transport fails: identical bytes at retry, with the later mutation still pending.
        assert_eq!(first.text(),m.prepare()?.text());
        m.commit(&first)?;assert!(m.commit(&first).is_err());
        let second=m.prepare()?;assert!(!second.is_full());
        assert_eq!(val(&second)["entries"].as_array().unwrap().len(),2);
        assert!(second.text().contains("bash"));m.commit(&second)?;
        m.observe(&s,Observation::Shell{name:"bash".into()})?;
        let third=m.prepare()?;assert_eq!(val(&third)["entries"],json!([{"source":"clock","unix_seconds":1}]));Ok(())
    }
    #[test]
    fn compaction_cancels_old_receipt_and_sends_full_exactly_once()->Result<()>{
        let s=scope();let mut m=EnvManager::new(s.clone());m.register(SourceKind::Shell,DisplayMode::Delta)?;
        m.observe(&s,Observation::Shell{name:"zsh".into()})?;let a=m.prepare()?;m.commit(&a)?;
        let stale=m.prepare()?;assert!(stale.text().is_empty());
        let next=Uuid::new_v4();m.after_compaction(&s,next)?;assert!(m.commit(&stale).is_err());
        assert!(m.after_compaction(&s,Uuid::new_v4()).is_err());
        assert!(m.observe(&s,Observation::Shell{name:"sh".into()}).is_err());
        let f=m.prepare()?;assert!(f.is_full() && f.text().contains("zsh"));
        assert!(m.prepare()?.is_full());m.commit(&f)?;
        let f=m.prepare()?;assert!(f.text().is_empty() && !f.is_full());Ok(())
    }
    #[test]
    fn background_cursor_retention_and_gaps()->Result<()>{
        let s=scope();let mut m=EnvManager::new(s.clone());m.register(SourceKind::BackgroundExec,DisplayMode::Delta)?;
        let job=Uuid::new_v4();let event=|offset|Observation::BackgroundExec{job,offset,message:format!("completed step {offset}")};
        m.observe(&s,event(0))?;let a=m.prepare()?;
        for n in 1..=40{m.observe(&s,event(n))?;}m.commit(&a)?;
        let tail=m.prepare()?;let data=val(&tail);let entries=data["entries"].as_array().unwrap();
        assert_eq!(entries.len(),MAX_EVENTS);assert_eq!(entries.last().unwrap()["offset"],40);
        assert_eq!(data["background_tail_truncated"],true);m.commit(&tail)?;
        m.observe(&s,event(40))?;m.observe(&s,event(12))?;
        assert!(m.observe(&s,Observation::BackgroundExec{job,offset:40,message:"conflict".into()}).is_err());
        assert!(m.prepare()?.text().is_empty());Ok(())
    }
    #[test]
    fn scoped_public_projection_and_missing_usage_not_zero()->Result<()>{
        let s=scope();let other=scope();let mut m=EnvManager::new(s.clone());
        for k in [SourceKind::FileChange,SourceKind::Shell,SourceKind::PeerTask,SourceKind::Usage,SourceKind::BackgroundExec]{m.register(k,DisplayMode::Delta)?;}
        let ch=|path:&str|Observation::FileChange{group:s.group,task:other.task,path:path.into(),operation:"modified".into()};
        for path in ["/usr/bin","a/../../secret","C:/secret",r"C:\Users\a","//server/share","~/.ssh","a//b"]{assert!(m.observe(&s,ch(path)).is_err());}
        assert!(m.observe(&other,ch("src/main.rs")).is_err());
        assert!(m.observe(&s,Observation::Shell{name:"/bin/bash".into()}).is_err());
        assert!(m.observe(&s,Observation::PeerTask{group:other.group,task:other.task,status:"running".into()}).is_err());
        assert!(m.observe(&s,Observation::PeerTask{group:s.group,task:s.task,status:"running".into()}).is_err());
        assert!(m.observe(&s,Observation::BackgroundExec{job:Uuid::new_v4(),offset:1,message:"cwd=/home/u".into()}).is_err());
        m.observe(&s,Observation::PeerTask{group:s.group,task:other.task,status:"running".into()})?;
        m.observe(&s,Observation::Usage{context_used:Some(0),context_limit:None,read:Some(5),write:None,cache_read:None,cache_write:None})?;
        let f=m.prepare()?;let rendered=f.text();assert!(rendered.contains("running"));assert!(rendered.contains("context_used"));
        for k in ["model","profile","context_limit","cache_read", "cache_write", "proxy","shell"]{assert!(!rendered.contains(k));}
        assert!(m.unregister(SourceKind::PeerTask).is_err());
        assert!(m.register(SourceKind::Usage,DisplayMode::Continuous).is_err());
        assert_eq!(m.registrations().count(),5);
        m.commit(&f)?;m.unregister(SourceKind::PeerTask)?;
        let mut next=m.prepare()?;assert!(!next.text().contains("running"));
        m.cancel_unsent(&next)?;assert!(m.commit(&next).is_err());
        m.register(SourceKind::Usage,DisplayMode::Continuous)?;
        next=m.prepare()?;assert!(next.text().contains("context_used"));Ok(())
    }
    #[test]
    fn worst_case_full_projection_fits_and_foreign_receipt_cannot_advance()->Result<()>{
        let s=scope();let mut m=EnvManager::new(s.clone());
        m.register(SourceKind::FileChange,DisplayMode::Delta)?;m.register(SourceKind::BackgroundExec,DisplayMode::Delta)?;
        for i in 0..MAX_ENTITIES{
            m.observe(&s,Observation::FileChange{group:s.group,task:s.task,path:format!("{i:02}{}", "\"".repeat(238)),operation:"modified".into()})?;
        }
        let job=Uuid::new_v4();
        for n in 0..MAX_EVENTS{
            m.observe(&s,Observation::BackgroundExec{job,offset:n as u64,message:"\"".repeat(192)})?;
        }
        let f=m.prepare()?;assert!(f.text().len()<MAX_BYTES);
        let mut second=EnvManager::new(s);let other=second.prepare()?;
        assert!(m.commit(&other).is_err());assert!(second.commit(&f).is_err());m.commit(&f)?;Ok(())
    }
    #[test]
    fn named_peer_replays_status_only_changes_and_scope_isolation()->Result<()>{
        let s=scope(); let other=scope(); let mut m=EnvManager::new(s.clone());
        m.register(SourceKind::PeerTask,DisplayMode::Delta)?;
        let ob=|group,task,title:&str,status:&str|Observation::PeerTaskNamed{group,task,title:title.into(),status:status.into()};
        for bad in [ob(other.group,other.task,"外部任务","running"),
            ob(s.group,s.task,"本任务","running"),
            ob(s.group,other.task,"bad\ncontrol","running"),
            ob(s.group,other.task,&"界".repeat(129),"running")]{
            assert!(m.observe(&s,bad).is_err());
        }
        m.observe(&s,ob(s.group,other.task,"文献复核","pending"))?;
        let f=m.prepare()?;assert_eq!(val(&f)["entries"][0]["title"],"文献复核");m.commit(&f)?;
        m.observe(&s,ob(s.group,other.task,"文献复核","pending"))?;
        let f=m.prepare()?;assert!(f.text().is_empty());m.commit(&f)?;
        m.observe(&s,ob(s.group,other.task,"文献复核","running"))?;
        let f=m.prepare()?;assert_eq!(val(&f)["entries"][0]["status"],"running");m.commit(&f)?;
        m.observe(&s,ob(s.group,other.task,"/home/u/private","running"))?;
        let f=m.prepare()?;assert!(val(&f)["entries"][0].get("title").is_none());m.commit(&f)?;
        m.observe(&s,Observation::PeerTask{group:s.group,task:other.task,status:"succeeded".into()})?;
        let f=m.prepare()?;assert_eq!(val(&f)["entries"].as_array().unwrap().len(),1);
        assert_eq!(val(&f)["entries"][0]["status"],"succeeded");
        assert!(!f.text().contains("/home"));Ok(())
    }
    #[test]
    fn peer_membership_reset_preserves_pending_watermark_and_current_full_state()->Result<()>{
        let s=scope();let mut m=EnvManager::new(s.clone());
        m.register(SourceKind::PeerTask,DisplayMode::Delta)?;
        let a=Uuid::new_v4();let b=Uuid::new_v4();
        let peer=|task,title:&str,status:&str|Observation::PeerTaskNamed{group:s.group,task,title:title.into(),status:status.into()};
        m.observe(&s,peer(a,"Former sibling","pending"))?;
        m.observe(&s,peer(b,"Remaining sibling","pending"))?;
        let full=m.prepare()?;assert!(full.is_full());m.commit(&full)?;
        m.observe(&s,peer(b,"Remaining sibling","running"))?;
        let pending=m.prepare()?;
        assert!(!pending.text().contains("Former sibling"));
        let foreign=scope();
        assert!(m.retain_peers(&foreign,&BTreeSet::from([b])).is_err());
        assert!(m.retain_peers(&s,&BTreeSet::from([s.task])).is_err());
        m.retain_peers(&s,&BTreeSet::from([b]))?;
        // A pending frame may already have reached the wire. Its immutable
        // receipt cannot advance through a concurrent membership reset.
        assert_eq!(m.prepare()?.text(),pending.text());m.commit(&pending)?;
        let reset=m.prepare()?;let value=val(&reset);
        let rows=value["entries"].as_array().unwrap();
        assert_eq!(value["mode"],"delta");assert_eq!(rows.len(),2);
        assert_eq!(rows[0]["source"],"peer_task_reset");
        assert_eq!(rows[1]["task"],b.to_string());assert_eq!(rows[1]["status"],"running");
        assert!(!reset.text().contains(&a.to_string())&&!reset.text().contains("Former sibling"));
        m.commit(&reset)?;
        let empty=m.prepare()?;assert!(empty.text().is_empty());m.commit(&empty)?;
        let next=Uuid::new_v4();m.after_compaction(&s,next)?;
        let full=m.prepare()?;assert!(full.is_full());
        assert!(!full.text().contains("peer_task_reset")&&!full.text().contains("Former sibling"));
        assert_eq!(val(&full)["entries"][0]["task"],b.to_string());
        Ok(())
    }
    #[test]
    fn unicode_named_peers_fit_full_frame()->Result<()>{
        let s=scope();let mut m=EnvManager::new(s.clone());
        m.register(SourceKind::PeerTask,DisplayMode::Delta)?;
        m.register(SourceKind::BackgroundExec,DisplayMode::Delta)?;
        for _ in 0..MAX_ENTITIES{
            m.observe(&s,Observation::PeerTaskNamed{group:s.group,task:Uuid::new_v4(),
                title:"𠀀".repeat(128),status:"interrupted".into()})?;
        }
        let job=Uuid::new_v4();
        for n in 0..MAX_EVENTS{
            m.observe(&s,Observation::BackgroundExec{job,offset:n as u64,message:"\"".repeat(192)})?;
        }
        let f=m.prepare()?;assert!(f.text().len()<MAX_BYTES);
        assert_eq!(val(&f)["entries"].as_array().unwrap().len(),MAX_ENTITIES+MAX_EVENTS);
        Ok(())
    }
    #[test]
    fn file_receipts_distinguish_repeated_writes_and_replay()->Result<()>{
        let s=scope();let mut m=EnvManager::new(s.clone());m.register(SourceKind::FileChange,DisplayMode::Delta)?;
        let obs=|rev| Observation::FileChangeAt{group:s.group,task:s.task,path:"资料/论文.md".into(),operation:"modified".into(),revision:rev};
        m.observe(&s,obs(2))?; let f=m.prepare()?;m.commit(&f)?;
        m.observe(&s,obs(2))?;m.observe(&s,obs(1))?;let f=m.prepare()?;assert!(f.text().is_empty());m.commit(&f)?;
        m.observe(&s,obs(3))?; let f=m.prepare()?;assert_eq!(val(&f)["entries"][0]["revision"],3);Ok(())
    }
}

#[cfg(test)]
mod host_metadata_tests{
    use super::*;
    #[test]
    fn continuous_delta_ack_compaction_and_projection_privacy()->Result<()>{
        let scope=EnvScope::new(Uuid::new_v4(),Uuid::new_v4(),Uuid::new_v4());
        let mut m=EnvManager::new(scope.clone());
        m.register(SourceKind::Resources,DisplayMode::Continuous)?;
        m.register(SourceKind::NativeToolchains,DisplayMode::Delta)?;
        m.register(SourceKind::PythonEnvironment,DisplayMode::Delta)?;
        m.register(SourceKind::CleanupAdvice,DisplayMode::Delta)?;
        for forbidden in [json!({"path":"C:/Users/private/bin"}),json!({"path":"/home/private"}),json!({"path":"/etc/secret"}),json!({"token":"bearer SECRET"}),json!({"raw":"a".repeat(513)})]{
            assert!(HostMetadata::checked(SourceKind::NativeToolchains,forbidden).is_err());
        }
        let observation=|kind,value|->Result<Observation>{Ok(Observation::HostMetadata{group:scope.group,metadata:HostMetadata::checked(kind,value)?})};
        m.observe(&scope,observation(SourceKind::Resources,json!({"cpu_percent":null,"disk":{"available_bytes":512,"low_space":true}}))?)?;
        m.observe(&scope,observation(SourceKind::NativeToolchains,json!({"node":{"version":"22.10.0","locator":"managed node"}}))?)?;
        m.observe(&scope,observation(SourceKind::PythonEnvironment,json!({"venv":{"version":"3.12","locator":".venv"}}))?)?;
        m.observe(&scope,observation(SourceKind::CleanupAdvice,json!({"status":"low_space","candidates":[{"path":"tmp/source.tmp","size":512}]}))?)?;
        let a=m.prepare()?;
        assert!(a.is_full());assert!(a.text().contains("22.10.0")&&a.text().contains("tmp/source.tmp"));
        m.observe(&scope,observation(SourceKind::NativeToolchains,json!({"node":{"version":"24.0.0","locator":"managed node"}}))?)?;
        assert_eq!(m.prepare()?.text(),a.text());m.commit(&a)?;
        let b=m.prepare()?;assert!(!b.is_full());
        assert!(b.text().contains("24.0.0")&&b.text().contains("resources")&&!b.text().contains("cleanup_advice")&&!b.text().contains("python_environment"));m.commit(&b)?;
        let c=m.prepare()?;assert!(c.text().contains("resources")&&!c.text().contains("toolchains"));m.commit(&c)?;
        m.after_compaction(&scope,Uuid::new_v4())?;
        let full=m.prepare()?;assert!(full.is_full()&&full.text().contains("cleanup_advice")&&full.text().contains("python_environment"));
        Ok(())
    }
    #[test]
    fn metadata_sources_reserve_wire_budget_amid_hot_peers_and_events()->Result<()>{
        let scope=EnvScope::new(Uuid::new_v4(),Uuid::new_v4(),Uuid::new_v4());
        let mut m=EnvManager::new(scope.clone());
        for kind in [SourceKind::Resources,SourceKind::PythonEnvironment,SourceKind::NativeToolchains,SourceKind::CleanupAdvice]{
            m.register(kind,DisplayMode::Delta)?;
            let (_,limit)=kind.metadata_source().unwrap();
            let mut rows=Vec::new();
            loop{
                rows.push("\"".repeat(250));
                if HostMetadata::checked(kind,json!({"rows":rows})).is_err(){rows.pop();break}
            }
            let metadata=HostMetadata::checked(kind,json!({"rows":rows}))?;
            assert!(serde_json::to_vec(&metadata.projection)?.len()<=limit);
            m.observe(&scope,Observation::HostMetadata{group:scope.group,metadata})?;
        }
        m.register(SourceKind::Clock,DisplayMode::Continuous)?;
        m.observe(&scope,Observation::Clock{unix_seconds:1})?;
        m.register(SourceKind::Usage,DisplayMode::Delta)?;
        m.observe(&scope,Observation::Usage{context_used:None,context_limit:None,read:None,write:None,cache_read:None,cache_write:None})?;
        m.register(SourceKind::MissingLiterature,DisplayMode::Delta)?;
        let issue=json!({"source":"missing_literature","snapshot":{"issues":[{"title":"x".repeat(3900)}]}});
        assert!(serde_json::to_vec(&issue)?.len()<=4096);
        let seq=m.bump()?;
        m.latest.insert((SourceKind::MissingLiterature,String::new()),(seq,issue));
        m.register(SourceKind::PeerTask,DisplayMode::Delta)?;
        m.register(SourceKind::BackgroundExec,DisplayMode::Delta)?;
        for _ in m.latest.len()..HOST_METADATA_ENTITIES{
            m.observe(&scope,Observation::PeerTaskNamed{group:scope.group,task:Uuid::new_v4(),title:"𠀀".repeat(128),status:"running".into()})?;
        }
        let job=Uuid::new_v4();
        for n in 0..MAX_EVENTS{m.observe(&scope,Observation::BackgroundExec{job,offset:n as u64,message:"\"".repeat(192)})?;}
        let f=m.prepare()?;assert!(f.text().len()<=MAX_BYTES);Ok(())
    }
}
