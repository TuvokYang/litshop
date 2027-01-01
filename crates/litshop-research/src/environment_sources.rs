//! Actual host observations. No platform environment reads, filesystem scans or stdout scraping.
//! Every source is scoped to one project revision, actor and epoch. The private registry
//! forwards committed workspace receipt notifications to live authorized subscribers only.
use crate::{environment_awareness::{DisplayMode,EnvManager,EnvScope,Observation,SourceKind},research_session::ResearchSessionLease,study_scheduler::{StudySnapshot,TaskStatus},study_workspace::{MutationKind,MutationReceipt}};
use anyhow::{ensure,Context,Result};
use litshop_plugins::{acp_sessions::{EnvironmentDelivery,SessionManager,SessionUsageSnapshot,TurnEnvironment},agent_telemetry::{CanonicalTokens,CumulativeUsage},turn_transcript::TranscriptScope};
use std::{path::{Path,PathBuf},sync::{Arc,Mutex,OnceLock,Weak},time::{SystemTime,UNIX_EPOCH,Instant,Duration},sync::atomic::{AtomicUsize,Ordering}};
use uuid::Uuid;
#[path="environment_platform_sources.rs"] mod platform_sources;
use platform_sources::PlatformRefresh;

// Reconciliation owns an optional device-cache SQLite writer and can scan a
// bounded publication index when it changes. Keep that work off the ACP/UI
// thread, one pending job per session and at most two globally. A stale,
// canceled, or busy observation never blocks the Agent or grants access.
struct ReferenceRefresh {
    state:Arc<Mutex<RefreshState>>,
    enabled:bool,
}
#[derive(Default)]
struct RefreshState {
    running:bool,
    last_attempt:Option<Instant>,
    latest:Option<Arc<crate::reference_reconciliation::ReferenceSyncReceipt>>,
}
static REFRESH_ACTIVE:AtomicUsize=AtomicUsize::new(0);
struct RefreshPermit(Arc<Mutex<RefreshState>>);
impl Drop for RefreshPermit{
    fn drop(&mut self){
        if let Ok(mut s)=self.0.lock(){s.running=false;}
        REFRESH_ACTIVE.fetch_sub(1,Ordering::AcqRel);
    }
}
impl ReferenceRefresh {
    fn new()->Self{Self{state:Arc::new(Mutex::new(RefreshState::default())),enabled:true}}
    #[cfg(test)]
    fn disabled()->Self{Self{state:Arc::new(Mutex::new(RefreshState::default())),enabled:false}}
    fn latest(&self)->Option<Arc<crate::reference_reconciliation::ReferenceSyncReceipt>>{
        self.state.lock().ok()?.latest.clone()
    }
    fn schedule(&self,lease:&Arc<ResearchSessionLease>){
        if !self.enabled{return}
        let Ok(mut s)=self.state.lock()else{return};
        if s.running || s.last_attempt.is_some_and(|t|t.elapsed()<Duration::from_secs(1)){return}
        let mut active=REFRESH_ACTIVE.load(Ordering::Acquire);
        loop {
            if active>=2{return}
            match REFRESH_ACTIVE.compare_exchange_weak(active,active+1,Ordering::AcqRel,Ordering::Acquire){
                Ok(_)=>break,Err(actual)=>active=actual,
            }
        }
        s.running=true;s.last_attempt=Some(Instant::now());
        drop(s);
        let permit=RefreshPermit(self.state.clone());
        let weak=Arc::downgrade(lease);
        // If spawning fails the closure is dropped, releasing the permit.
        let _=std::thread::Builder::new().name("litshop-reference-observation".into()).spawn(move||{
            let _permit=permit;
            let deadline=Instant::now()+Duration::from_secs(20);
            let Some(lease)=weak.upgrade()else{return};
            let guard=||Instant::now()<deadline;
            if let Ok(receipt)=lease.refresh_missing_literature_observation(&guard){
                if guard()&&lease.is_live(){
                    if let Ok(mut s)=_permit.0.lock(){s.latest=Some(Arc::new(receipt));}
                }
            }
        });
    }
}
fn peer_status(status:TaskStatus)->&'static str{
    match status{
        TaskStatus::Pending=>"pending",TaskStatus::Claimed=>"claimed",TaskStatus::Running=>"running",
        TaskStatus::Succeeded=>"succeeded",TaskStatus::Failed=>"failed",TaskStatus::Cancelled=>"cancelled",
        TaskStatus::Interrupted=>"interrupted",TaskStatus::Invalidated=>"invalidated",
    }
}
/// A peer title is display metadata, not a broader task-data grant.
/// Never cache a transformed prefix: the same live credential matcher may
/// learn a complete secret later, without any scheduler revision change.
/// A complete bounded title remains matchable at the transport's current
/// guard; an oversized, control-containing or path-like title is status-only.
fn safe_peer_title(title:&str,guard:&litshop_plugins::execution_result_guard::ResultGuard)->Option<String>{
    (!title.trim().is_empty()&&title.chars().count()<=128&&!title.chars().any(char::is_control)
        &&!title.contains(['/', '\\'])&&guard.check_bytes(title.as_bytes()).is_ok()).then(||title.to_owned())
}
#[cfg(test)]
#[test]
fn safe_peer_title_preserves_complete_text_or_omits_title(){
    const KNOWN:&str="SYNTHETIC_CUTOFF_LITERAL";
    let guard=litshop_plugins::execution_result_guard::ResultGuard::default();
    guard.replace_matcher(Arc::new(|bytes|bytes.windows(KNOWN.len()).any(|w|w==KNOWN.as_bytes())));
    assert!(safe_peer_title(&format!("{}{KNOWN}","q".repeat(120)),&guard).is_none());
    assert!(safe_peer_title("SYNTHETIC_CUTOFF_\nLITERAL",&guard).is_none());
    assert!(safe_peer_title("Short\ncontrol",&guard).is_none());
    assert!(safe_peer_title(&format!("{}/private/synthetic","q".repeat(130)),&guard).is_none());
    assert!(safe_peer_title("/private/synthetic",&guard).is_none());
    assert!(safe_peer_title(KNOWN,&guard).is_none());
    assert_eq!(safe_peer_title("Safe sibling",&guard).as_deref(),Some("Safe sibling"));
    let exact="字".repeat(128);assert_eq!(safe_peer_title(&exact,&guard),Some(exact));
    assert!(safe_peer_title(&"字".repeat(129),&guard).is_none());
}
struct Sources {
    manager: EnvManager,
    peer_revision: Option<u64>,
    file_sequence:u64,
    limited:bool,
    cleanup_paths:std::collections::BTreeSet<String>,
}
pub struct HostEnvironment {
    root:PathBuf, project_revision:u64, group:Uuid, task:Uuid, scheduled:bool,
    /// File metadata requires a reviewed transaction-list ceiling AND workspace automatic read.
    files:bool, peers:bool, literature:bool, lease:Option<Weak<ResearchSessionLease>>,
    inner:Arc<Mutex<Sources>>,
    reference_refresh:ReferenceRefresh,
    platform:Option<PlatformRefresh>,
    result_guard:litshop_plugins::execution_result_guard::ResultGuard,
}
static RECEIPT_READERS:OnceLock<Mutex<Vec<Weak<HostEnvironment>>>>=OnceLock::new();

impl HostEnvironment {
    /// SessionManager checks the exact frozen transcript and actor token again at registration.
    /// The archive/filing label alone never enables project, workspace or execution observations.
    pub fn bind(sessions:&SessionManager,local:&str,root:&Path,scope:&TranscriptScope,
        lease:Option<&Arc<ResearchSessionLease>>,allow_workspace_read:bool)->Result<Arc<Self>> {
        let status=sessions.status(local).context("research actor missing")?;
        Self::bind_epoch(local,&status.session_epoch,root,scope,lease,allow_workspace_read,sessions.result_guard(),|env|sessions.bind_turn_environment(local,&status.session_epoch,scope,env))
    }
    /// Same observation policy, bound before the private staged actor can be
    /// committed. Initial sampling failure leaves the source untouched.
    pub fn bind_compaction(candidate:&litshop_plugins::acp_sessions::CompactionContinuation,root:&Path,scope:&TranscriptScope,
        lease:Option<&Arc<ResearchSessionLease>>,allow_workspace_read:bool,
        result_guard:litshop_plugins::execution_result_guard::ResultGuard)->Result<Arc<Self>> {
        let status=candidate.status().context("staged research actor missing")?;
        Self::bind_epoch(&status.local_id,&status.session_epoch,root,scope,lease,allow_workspace_read,result_guard,|env|candidate.bind_environment(env))
    }
    fn bind_epoch(local:&str,session_epoch:&str,root:&Path,scope:&TranscriptScope,lease:Option<&Arc<ResearchSessionLease>>,allow_workspace_read:bool,
        result_guard:litshop_plugins::execution_result_guard::ResultGuard,bind:impl FnOnce(Arc<Self>)->Result<()>)->Result<Arc<Self>> {
        let group=Uuid::parse_str(scope.project_id.as_deref().context("missing research group")?)?;
        let task=Uuid::parse_str(scope.task_id.as_deref().unwrap_or(local))?;
        let generation=scope.project_revision.context("missing project revision")?;
        let epoch=Uuid::parse_str(session_epoch)?;
        let project_matches=lease.is_some_and(|l|l.project_root()==Some(root)&&
            l.project_binding()==scope.project_id.as_deref().map(|p|(p,generation)));
        let has=|name:&str|project_matches && lease.is_some_and(|l|l.tool_names().iter().any(|n|n==name));
        let files=allow_workspace_read&&has("list_workspace_transactions");
        let peers=has("list_study_tasks");
        let literature=has("list_study_references")||has("get_study_reference");
        let workspace_metadata=allow_workspace_read&&has("read_workspace_file")
            &&lease.is_some_and(|l|l.environment_workspace_root().is_ok_and(|p|p.is_some()));
        let platform=project_matches.then(||PlatformRefresh::new(workspace_metadata));
        let mut manager=EnvManager::new(EnvScope::new(group,task,epoch));
        manager.register(SourceKind::Clock,DisplayMode::Continuous)?;
        manager.register(SourceKind::Usage,DisplayMode::Delta)?;
        if let Some(p)=&platform{for (k,m) in p.kinds(){manager.register(k,m)?;}}
        if literature{manager.register(SourceKind::MissingLiterature,DisplayMode::Delta)?;}
        if files{manager.register(SourceKind::FileChange,DisplayMode::Delta)?;}
        if peers{manager.register(SourceKind::PeerTask,DisplayMode::Delta)?;}
        // Reserve fixed channel slots before a high-fanout schedule can fill the bounded projection.
        let env_scope=manager.scope().clone();
        manager.observe(&env_scope,Observation::Clock{unix_seconds:i64::try_from(SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs())?})?;
        manager.observe(&env_scope,Observation::Usage{context_used:None,context_limit:None,read:None,write:None,cache_read:None,cache_write:None})?;
        if literature {manager.observe(&env_scope,Observation::MissingLiterature{group,summary:lease.context("missing research lease")?.missing_literature_context(None)?})?;}
        if let Some(p)=&platform{for metadata in p.metadata(){manager.observe(&env_scope,Observation::HostMetadata{group,metadata})?;}}
        let env=Arc::new(Self{root:root.to_owned(),project_revision:generation,group,task,scheduled:scope.task_id.is_some(),files,peers,literature,
            lease:lease.map(Arc::downgrade),reference_refresh:ReferenceRefresh::new(),platform,result_guard,inner:Arc::new(Mutex::new(Sources{manager,peer_revision:None,file_sequence:0,limited:false,cleanup_paths:Default::default()}))});
        if project_matches{if let Some(l)=lease{l.bind_environment_writer(task)?;}}
        bind(env.clone())?;
        if literature{if let Some(l)=lease{env.reference_refresh.schedule(l);}}
        if let (Some(p),Some(l))=(&env.platform,lease){p.schedule(l,vec![]);}
        if files||workspace_metadata{
            let mut readers=RECEIPT_READERS.get_or_init(Default::default).lock().map_err(|_|anyhow::anyhow!("environment readers unavailable"))?;
            readers.retain(|r|r.strong_count()>0);readers.push(Arc::downgrade(&env));
        }
        Ok(env)
    }

    #[cfg(test)]
    pub(crate) fn test_peer_projection(&self)->Vec<serde_json::Value>{
        self.inner.lock().unwrap().manager.test_peer_projection()
    }
    pub fn wants_peers(&self)->bool{self.peers}
    pub(crate) fn peer_observation_live(&self)->bool{
        self.peers&&self.lease.as_ref().and_then(Weak::upgrade).is_some_and(|l|l.is_live())
    }
    pub(crate) fn needs_schedule_revision(&self,revision:u64)->bool{
        self.peer_observation_live()&&self.inner.lock().is_ok_and(|s|s.peer_revision.is_none_or(|seen|revision>seen))
    }
    /// Already-loaded, owner-scoped scheduler projection. No polling disk or serializing task outputs.
    pub fn observe_schedule(&self,root:&Path,project:&str,generation:u64,snapshot:&StudySnapshot){
        if !self.peers||root!=self.root||Uuid::parse_str(project).ok()!=Some(self.group)||generation!=self.project_revision
            ||!self.lease.as_ref().and_then(Weak::upgrade).is_some_and(|l|l.is_live()){return}
        let Ok(mut s)=self.inner.lock()else{return};
        if s.peer_revision.is_some_and(|r|r>=snapshot.revision){return}
        let scope=s.manager.scope().clone();
        // A normal coordinator conversation is anchored at the project root; a scheduled
        // task receives only its siblings. Never expose child/uncle outputs or prompts.
        let parent=if self.scheduled{
            let Some(current)=snapshot.tasks.iter().find(|t|Uuid::parse_str(&t.id).ok()==Some(self.task))else{
                if s.manager.retain_peers(&scope,&Default::default()).is_err(){s.limited=true;}
                s.peer_revision=Some(snapshot.revision);
                return;
            };
            current.parent_id.as_deref()
        }else{None};
        let visible=snapshot.tasks.iter().filter(|t|t.parent_id.as_deref()==parent)
            .filter_map(|t|Uuid::parse_str(&t.id).ok()).filter(|id|*id!=self.task&&!id.is_nil()).collect();
        if s.manager.retain_peers(&scope,&visible).is_err(){s.limited=true;return;}
        for t in snapshot.tasks.iter().filter(|t|t.parent_id.as_deref()==parent){
            let Ok(id)=Uuid::parse_str(&t.id)else{continue};if id==self.task||id.is_nil(){continue}
            let status=peer_status(t.status);
            let observation=match safe_peer_title(&t.title,&self.result_guard){
                Some(title)=>Observation::PeerTaskNamed{group:self.group,task:id,status:status.into(),title},
                None=>Observation::PeerTask{group:self.group,task:id,status:status.into()},
            };
            if s.manager.observe(&scope,observation).is_err(){s.limited=true;}
        }
        s.peer_revision=Some(snapshot.revision);
    }
}

/// Called only AFTER the platform transaction returns its durable, exact commit receipt.
/// Task identity comes from the host-approved actor binding, never from tool arguments or argv.
pub(crate) fn committed_file(root:&Path,generation:u64,author:Uuid,r:&MutationReceipt){
    let Some(readers)=RECEIPT_READERS.get()else{return};
    let Ok(mut readers)=readers.lock()else{return};
    readers.retain(|weak|{
        let Some(e)=weak.upgrade()else{return false};
        if e.group==r.project_id&&e.root==root&&e.project_revision==generation{
            if let Ok(mut s)=e.inner.lock(){
                if e.platform.as_ref().is_some_and(|p|p.workspace) && (e.files||e.task==author)
                    &&r.target.starts_with("tmp/")&&[".tmp",".temp",".part"].iter().any(|x|r.target.ends_with(x)){
                    if matches!(r.kind,MutationKind::Delete){s.cleanup_paths.remove(&r.target);}
                    else if s.cleanup_paths.len()<8{s.cleanup_paths.insert(r.target.clone());}
                }
                if !e.files||e.task==author{return true}
                let operation=match r.kind{MutationKind::Create|MutationKind::CreateDirectory=>"created",MutationKind::Replace=>"modified",MutationKind::Restore=>"restore",MutationKind::Delete=>"deleted"};
                let scope=s.manager.scope().clone();
                s.file_sequence=s.file_sequence.saturating_add(1);let revision=s.file_sequence;
                if s.manager.observe(&scope,Observation::FileChangeAt{group:r.project_id,task:author,path:r.target.clone(),operation:operation.into(),revision}).is_err(){s.limited=true;}
            }
        }
        true
    });
}
impl TurnEnvironment for HostEnvironment{
    fn prepare(&self,usage:&SessionUsageSnapshot)->Result<EnvironmentDelivery>{
        // The ACP transport separately checks its exact live authority immediately before send.
        if self.files||self.peers||self.literature||self.platform.is_some(){ensure!(self.lease.as_ref().and_then(Weak::upgrade).is_some_and(|l|l.is_live()),"environment grant expired");}
        let literature=if self.literature{
            let lease=self.lease.as_ref().and_then(Weak::upgrade).context("research environment unavailable")?;
            self.reference_refresh.schedule(&lease);
            let receipt=self.reference_refresh.latest();
            Some(lease.missing_literature_context(receipt.as_deref())?)
        }else{None};
        let platform=if let Some(p)=&self.platform{
            let lease=self.lease.as_ref().and_then(Weak::upgrade).context("research environment unavailable")?;
            let paths=self.inner.lock().map_err(|_|anyhow::anyhow!("environment unavailable"))?.cleanup_paths.iter().cloned().collect();
            p.schedule(&lease,paths);
            p.metadata()
        }else{vec![]};
        let mut s=self.inner.lock().map_err(|_|anyhow::anyhow!("environment unavailable"))?;
        let scope=s.manager.scope().clone();
        for metadata in platform{s.manager.observe(&scope,Observation::HostMetadata{group:self.group,metadata})?;}
        if let Some(summary)=literature{s.manager.observe(&scope,Observation::MissingLiterature{group:self.group,summary})?;}
        let now=i64::try_from(SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs())?;
        s.manager.observe(&scope,Observation::Clock{unix_seconds:now})?;
        let c=usage.context.as_ref();
        let tok=c.and_then(|c|match &c.cumulative{CumulativeUsage::Reported(raw)=>Some(CanonicalTokens::inclusive(raw)),_=>None}).unwrap_or_default();
        s.manager.observe(&scope,Observation::Usage{context_used:c.map(|c|c.used),context_limit:c.map(|c|c.size),read:tok.read,write:tok.write,cache_read:tok.read_cache,cache_write:tok.write_cache})?;
        let frame=s.manager.prepare()?;
        let data=if s.limited{let mut v:serde_json::Value=serde_json::from_str(frame.text())?;v["observations_limited"]=true.into();v.to_string()}else{frame.text().into()};
        let inner=self.inner.clone();
        Ok(EnvironmentDelivery{data,acknowledge:Box::new(move||{if let Ok(mut s)=inner.lock(){let _=s.manager.commit(&frame);}})})
    }
}

/// Coordinator uses an independent owner-reviewed scheduler actor rather
/// than ResearchSessionLease. Only the already-reviewed metadata workflow
/// binds this environment; the held scheduler supplies coarse same-project
/// root-task status/title/ID observations, not prompts, outputs, files,
/// permissions or additional turns.
const COORDINATOR_PEER_LIMIT:usize=16; // leaves space for five fixed host sources
struct CoordinatorSources{
    manager:EnvManager,
    peer_revision:Option<u64>,
    peer_limited:bool,
    /// If the existing EnvManager prepared an observation that has not been
    /// transport-acknowledged, the outer limited flag must also stay frozen.
    pending_wire:Option<String>,
}
impl CoordinatorSources{
    fn frame(&mut self)->Result<(crate::environment_awareness::EnvFrame,String)>{
        let frame=self.manager.prepare()?;
        let data=if let Some(data)=&self.pending_wire{data.clone()}else{
            let data=if self.peer_limited{
                let mut value:serde_json::Value=serde_json::from_str(frame.text())?;
                value["observations_limited"]=true.into();value.to_string()
            }else{frame.text().to_owned()};
            self.pending_wire=Some(data.clone());data
        };
        Ok((frame,data))
    }
    fn acknowledge(&mut self,frame:&crate::environment_awareness::EnvFrame){
        if self.manager.commit(frame).is_ok(){self.pending_wire=None;}
    }
}
pub(crate) struct CoordinatorEnvironment{
    root:PathBuf,generation:u64,
    inner:Arc<Mutex<CoordinatorSources>>,
    platform:PlatformRefresh,
    guard:litshop_plugins::acp::OwnedTurnGuard,
    result_guard:litshop_plugins::execution_result_guard::ResultGuard,
}
impl CoordinatorEnvironment{
    fn new(root:&Path,generation:u64,scope:EnvScope,guard:litshop_plugins::acp::OwnedTurnGuard,
        result_guard:litshop_plugins::execution_result_guard::ResultGuard)->Result<Self>{
        let mut manager=EnvManager::new(scope.clone());
        manager.register(SourceKind::Clock,DisplayMode::Continuous)?;
        manager.register(SourceKind::Usage,DisplayMode::Delta)?;
        manager.register(SourceKind::PeerTask,DisplayMode::Delta)?;
        let platform=PlatformRefresh::new(false);
        for(k,m) in platform.kinds(){manager.register(k,m)?;}
        // Reserve the fixed channels before any child metadata can fill the
        // budget. Scheduling/prepare still refresh these from actual data.
        manager.observe(&scope,Observation::Clock{unix_seconds:i64::try_from(SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs())?})?;
        manager.observe(&scope,Observation::Usage{context_used:None,context_limit:None,read:None,write:None,cache_read:None,cache_write:None})?;
        for metadata in platform.metadata(){manager.observe(&scope,Observation::HostMetadata{group:scope.group,metadata})?;}
        Ok(Self{root:root.to_owned(),generation,inner:Arc::new(Mutex::new(CoordinatorSources{manager,
            peer_revision:None,peer_limited:false,pending_wire:None})),platform,guard,result_guard})
    }
    pub(crate) fn needs_schedule_revision(&self,revision:u64)->bool{
        self.inner.lock().is_ok_and(|s|s.peer_revision.is_none_or(|seen|revision>seen))
    }
    /// The owner supplies its already verified sole StudyStore snapshot
    /// after proving the exact live Coordinator actor/epoch. The reviewed
    /// progress tool bounds its metadata to the first 32 tasks. Only root
    /// tasks in a smaller bounded subset of that same read projection can
    /// appear here; no new database read or wider task grant.
    pub(crate) fn observe_schedule(&self,root:&Path,project:&str,generation:u64,conversation:&str,epoch:&str,snapshot:&StudySnapshot){
        if root!=self.root||generation!=self.generation||!(self.guard)(){return}
        let Ok(mut state)=self.inner.lock()else{return};
        let scope=state.manager.scope().clone();
        if Uuid::parse_str(project).ok()!=Some(scope.group)||Uuid::parse_str(conversation).ok()!=Some(scope.task)
            ||Uuid::parse_str(epoch).ok()!=Some(scope.epoch)||state.peer_revision.is_some_and(|seen|snapshot.revision<=seen){return}
        let mut limited=snapshot.tasks.len()>crate::study_scheduler::COORDINATOR_METADATA_TASK_LIMIT;
        let mut peers=Vec::new();
        for task in snapshot.tasks.iter().take(crate::study_scheduler::COORDINATOR_METADATA_TASK_LIMIT){
            if task.parent_id.is_some(){continue}
            let Ok(task_id)=Uuid::parse_str(&task.id)else{limited=true;continue};
            if task_id.is_nil()||task_id==scope.task{continue}
            if peers.len()>=COORDINATOR_PEER_LIMIT{limited=true;continue}
            peers.push((task_id,task));
        }
        let visible=peers.iter().map(|(id,_)|*id).collect();
        if state.manager.retain_peers(&scope,&visible).is_err(){state.peer_limited=true;return;}
        for (task_id,task) in peers{
            let status=peer_status(task.status).to_owned();
            let observation=match safe_peer_title(&task.title,&self.result_guard){
                Some(title)=>Observation::PeerTaskNamed{group:scope.group,task:task_id,title,status},
                None=>{limited=true;Observation::PeerTask{group:scope.group,task:task_id,status}},
            };
            if state.manager.observe(&scope,observation).is_err(){limited=true;}
        }
        state.peer_limited=limited;state.peer_revision=Some(snapshot.revision);
    }
}
pub(crate) fn bind_coordinator_environment(sessions:&SessionManager,id:&str,root:&Path,scope:&TranscriptScope,
    guard:litshop_plugins::acp::OwnedTurnGuard)->Result<Arc<CoordinatorEnvironment>>{
    ensure!(guard()&&scope.task_id.is_none()&&scope.task_attempt_id.is_none(),"coordinator environment authority unavailable");
    let actor=sessions.status(id).context("coordinator environment actor missing")?;
    let group=Uuid::parse_str(scope.project_id.as_deref().context("missing research group")?)?;
    let generation=scope.project_revision.context("missing research generation")?;
    let epoch=Uuid::parse_str(&actor.session_epoch)?;
    let env=Arc::new(CoordinatorEnvironment::new(root,generation,EnvScope::new(group,Uuid::parse_str(id)?,epoch),guard,sessions.result_guard())?);
    sessions.bind_turn_environment(id,&actor.session_epoch,scope,env.clone())?;
    env.platform.schedule_host(env.guard.clone());
    Ok(env)
}
impl TurnEnvironment for CoordinatorEnvironment{
    fn prepare(&self,usage:&SessionUsageSnapshot)->Result<EnvironmentDelivery>{
        ensure!((self.guard)(),"coordinator environment authority expired");
        self.platform.schedule_host(self.guard.clone());
        let mut s=self.inner.lock().map_err(|_|anyhow::anyhow!("environment unavailable"))?;
        let scope=s.manager.scope().clone();
        for metadata in self.platform.metadata(){s.manager.observe(&scope,Observation::HostMetadata{group:scope.group,metadata})?;}
        let now=i64::try_from(SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs())?;
        s.manager.observe(&scope,Observation::Clock{unix_seconds:now})?;
        let c=usage.context.as_ref();
        let tok=c.and_then(|c|match &c.cumulative{CumulativeUsage::Reported(raw)=>Some(CanonicalTokens::inclusive(raw)),_=>None}).unwrap_or_default();
        s.manager.observe(&scope,Observation::Usage{context_used:c.map(|c|c.used),context_limit:c.map(|c|c.size),read:tok.read,write:tok.write,cache_read:tok.read_cache,cache_write:tok.write_cache})?;
        let (frame,data)=s.frame()?;let inner=self.inner.clone();
        Ok(EnvironmentDelivery{data,acknowledge:Box::new(move||{if let Ok(mut s)=inner.lock(){s.acknowledge(&frame);}})})
    }
}

#[cfg(test)]
mod coordinator_peer_tests{
    use super::*;
    use crate::study_scheduler::{StudyStore,TaskSpec};
    use litshop_plugins::execution_result_guard::ResultGuard;
    use serde_json::Value;
    use std::sync::atomic::AtomicBool;
    fn spec(title:&str,parent:Option<String>)->TaskSpec{
        TaskSpec{title:title.into(),prompt:"PRIVATE_FIXTURE_TASK_PROMPT".into(),dependencies:vec![],parent_id:parent,prompt_config:None}
    }
    fn setup()->Result<(tempfile::TempDir,PathBuf,StudyStore)>{
        let t=tempfile::tempdir_in(std::env::current_dir()?)?;
        let root=t.path().canonicalize()?;let path=root.join("schedule");std::fs::create_dir(&path)?;
        let store=StudyStore::create(&path,"Coordinator metadata fixture","")?;
        Ok((t,root,store))
    }
    fn peers(frame:&Value)->Vec<Value>{frame["entries"].as_array().unwrap().iter().filter(|r|r["source"]=="peer_task").cloned().collect()}
    fn revision(store:&StudyStore,id:&str)->Result<u64>{Ok(store.snapshot()?.tasks.iter().find(|t|t.id==id).context("Fixture task missing")?.revision)}
    fn frame(env:&CoordinatorEnvironment)->Result<(crate::environment_awareness::EnvFrame,String)>{
        env.inner.lock().unwrap().frame()
    }
    fn ack(env:&CoordinatorEnvironment,f:&crate::environment_awareness::EnvFrame){env.inner.lock().unwrap().acknowledge(f);}
    fn observe(env:&CoordinatorEnvironment,root:&Path,scope:&EnvScope,snapshot:&StudySnapshot){
        env.observe_schedule(root,&scope.group.to_string(),1,&scope.task.to_string(),&scope.epoch.to_string(),snapshot);
    }

    #[test]
    fn coordinator_peer_scope_delta_ack_reset_and_real_task_cancellation()->Result<()>{
        // Actual retained scheduler state; no actor launched by this unit
        // fixture and no synthetic execution result or provider claim.
        let (_temp,root,mut store)=setup()?;
        let parent=store.add_task(spec("Root planning",None))?;
        let child=store.add_task(spec("Root evidence",None))?;
        let moving=store.add_task(spec("Root move",None))?;
        let nested=store.add_task(spec("PRIVATE nested task",Some(parent.clone())))?;
        let private=store.add_task(spec("PRIVATE_SECRET_FIXTURE",None))?;
        let bad_path=store.add_task(spec("/home/private/peer",None))?;
        // The fixture-only literal starts at character 120: its first eight
        // bytes would be visible before a 128-character title cutoff. The
        // complete known pattern must be checked before any truncation.
        const CROSSING:&str="SYNTHETIC_CUTOFF_LITERAL";
        let crossing=store.add_task(spec(&format!("{}{CROSSING}","q".repeat(120)),None))?;
        let scope=EnvScope::new(Uuid::new_v4(),Uuid::new_v4(),Uuid::new_v4());
        let live=Arc::new(AtomicBool::new(true));let l=live.clone();
        let result_guard=ResultGuard::default();
        result_guard.replace_matcher(Arc::new(|bytes|bytes.windows(b"PRIVATE_SECRET_FIXTURE".len()).any(|w|w==b"PRIVATE_SECRET_FIXTURE")
            ||bytes.windows(CROSSING.len()).any(|w|w==CROSSING.as_bytes())));
        let env=CoordinatorEnvironment::new(&root,1,scope.clone(),Arc::new(move||l.load(Ordering::Acquire)),result_guard)?;
        let original=store.snapshot()?;
        // Foreign roots/project/epoch/main actor/generation are not a valid
        // schedule source even if the durable task IDs happen to match.
        for (other_root,group,generation,actor,epoch) in [
            (root.join("foreign"),scope.group,1,scope.task,scope.epoch),
            (root.clone(),Uuid::new_v4(),1,scope.task,scope.epoch),
            (root.clone(),scope.group,2,scope.task,scope.epoch),
            (root.clone(),scope.group,1,Uuid::new_v4(),scope.epoch),
            (root.clone(),scope.group,1,scope.task,Uuid::new_v4()),
        ]{env.observe_schedule(&other_root,&group.to_string(),generation,&actor.to_string(),&epoch.to_string(),&original);}
        assert!(env.inner.lock().unwrap().manager.test_peer_projection().is_empty());
        observe(&env,&root,&scope,&original);
        let (first,wire)=frame(&env)?;let rows=peers(&serde_json::from_str(&wire)?);
        assert_eq!(rows.len(),6);assert!(rows.iter().all(|r|r["status"]=="pending"));
        assert!(rows.iter().any(|r|r["task"]==child&&r["title"]=="Root evidence"));
        for omitted in ["PRIVATE_FIXTURE_TASK_PROMPT","PRIVATE nested task","PRIVATE_SECRET_FIXTURE","/home/private/peer"]{assert!(!wire.contains(omitted))}
        for id in [&private,&bad_path,&crossing]{assert!(rows.iter().any(|r|r["task"]==id.as_str()&&r.get("title").is_none()));}
        assert!(!wire.contains(&format!("{}{}","q".repeat(120),&CROSSING[..8])),"truncation must not expose any known literal prefix");
        assert!(!rows.iter().any(|r|r["task"]==nested));
        let child_revision=revision(&store,&child)?;
        store.cancel(&child,child_revision,"Owner cancelled pending task")?;
        let newer=store.snapshot()?;observe(&env,&root,&scope,&newer);
        let (_,retry)=frame(&env)?;assert_eq!(retry,wire,"unacknowledged frame remains exact despite later status");
        ack(&env,&first);
        let (delta,data)=frame(&env)?;let rows=peers(&serde_json::from_str(&data)?);
        assert_eq!(rows.len(),1);assert_eq!(rows[0]["task"],child);assert_eq!(rows[0]["status"],"cancelled");
        ack(&env,&delta);
        observe(&env,&root,&scope,&original); // stale revision cannot resurrect pending
        let (unchanged,data)=frame(&env)?;assert!(peers(&serde_json::from_str(&data)?).is_empty());ack(&env,&unchanged);
        // Owner moves an otherwise pending root task under another parent.
        let moving_revision=revision(&store,&moving)?;
        store.edit_task(&moving,moving_revision,spec("Move nested",Some(parent)))?;
        observe(&env,&root,&scope,&store.snapshot()?);
        let (reset,data)=frame(&env)?;let parsed:Value=serde_json::from_str(&data)?;
        assert!(parsed["entries"].as_array().unwrap().iter().any(|r|r["source"]=="peer_task_reset"));
        let rows=peers(&parsed);
        assert!(!rows.iter().any(|r|r["task"]==moving||r["task"]==nested));ack(&env,&reset);
        live.store(false,Ordering::Release);
        let head=store.snapshot()?.revision;
        store.add_task(spec("Should not be observed after revoke",None))?;
        observe(&env,&root,&scope,&store.snapshot()?);
        assert_eq!(env.inner.lock().unwrap().peer_revision,Some(head));
        Ok(())
    }

    #[test]
    fn coordinator_peer_dynamic_enrollment_cannot_hide_secret_in_cached_title_prefix()->Result<()>{
        // Real unchanged scheduler projection, one live matcher whose
        // contents change independently of the schedule. This mirrors the
        // host session credential registry, not an invented task transition.
        let (_temp,root,mut store)=setup()?;
        const LONG:&str="SYNTHETIC_NEWLY_ENROLLED_LONG";
        const SHORT:&str="SYNTHETIC_NEWLY_ENROLLED_SHORT";
        let long=store.add_task(spec(&format!("{}{LONG}","q".repeat(120)),None))?;
        let short=store.add_task(spec(SHORT,None))?;
        let control=store.add_task(spec("Synthetic\ncontrol title",None))?;
        let scope=EnvScope::new(Uuid::new_v4(),Uuid::new_v4(),Uuid::new_v4());
        let enrolled=Arc::new(AtomicBool::new(false));let matcher=enrolled.clone();let bound=enrolled.clone();
        let result_guard=ResultGuard::default();
        result_guard.replace_matcher_and_projector_with_dynamic_bound(
            Arc::new(move|bytes|matcher.load(Ordering::Acquire)&&[LONG,SHORT].iter().any(|v|bytes.windows(v.len()).any(|w|w==v.as_bytes()))),
            Arc::new(|_,_|None),Arc::new(move||if bound.load(Ordering::Acquire){SHORT.len().max(LONG.len())}else{0}));
        let env=CoordinatorEnvironment::new(&root,1,scope.clone(),Arc::new(||true),result_guard.clone())?;
        let snapshot=store.snapshot()?;observe(&env,&root,&scope,&snapshot);
        let (_pending,wire)=frame(&env)?;let rows=peers(&serde_json::from_str(&wire)?);
        assert_eq!(rows.len(),3);
        for id in [&long,&control]{assert!(rows.iter().any(|r|r["task"]==id.as_str()&&r["status"]=="pending"&&r.get("title").is_none()));}
        assert!(rows.iter().any(|r|r["task"]==short&&r["title"]==SHORT));
        assert!(!wire.contains(&format!("{}{}","q".repeat(120),&LONG[..8])));
        result_guard.check_bytes(wire.as_bytes())?;
        // Enrollment after preparation, before the transport's existing
        // guard. No new revision, no retroactive prompt rewrite, no ACK.
        enrolled.store(true,Ordering::Release);
        assert_eq!(store.snapshot()?,snapshot);
        assert!(!env.needs_schedule_revision(snapshot.revision));
        observe(&env,&root,&scope,&snapshot);
        let (_,retry)=frame(&env)?;assert_eq!(retry,wire);
        assert!(result_guard.check_bytes(retry.as_bytes()).is_err(),"same current guard as actual ACP worker pre-journal deny");
        assert!(result_guard.check_json(&serde_json::json!({"prompt":[{"type":"text","text":retry}]})).is_err(),"same current guard as actual ACP pre-wire JSON deny");
        let (_,still_pending)=frame(&env)?;assert_eq!(still_pending,wire,"denial never acknowledges or rewrites pending data");
        Ok(())
    }

    #[test]
    fn coordinator_peer_projection_limit_keeps_exact_pending_frame_until_ack()->Result<()>{
        let (_temp,root,mut store)=setup()?;
        store.add_task(spec("Initial root task",None))?;
        let scope=EnvScope::new(Uuid::new_v4(),Uuid::new_v4(),Uuid::new_v4());
        let env=CoordinatorEnvironment::new(&root,1,scope.clone(),Arc::new(||true),ResultGuard::default())?;
        observe(&env,&root,&scope,&store.snapshot()?);
        let (pending,old)=frame(&env)?;
        assert!(serde_json::from_str::<Value>(&old)?["observations_limited"].is_null());
        for n in 0..34{store.add_task(spec(&format!("Bounded root {n}"),None))?;}
        let snapshot=store.snapshot()?;
        observe(&env,&root,&scope,&snapshot);
        let (_,retry)=frame(&env)?;assert_eq!(old,retry,"limit marker does not mutate pending bytes");
        ack(&env,&pending);
        let (delta,data)=frame(&env)?;let parsed:Value=serde_json::from_str(&data)?;
        assert_eq!(parsed["observations_limited"],true);
        let visible=env.inner.lock().unwrap().manager.test_peer_projection();
        let expected=snapshot.tasks.iter().take(crate::study_scheduler::COORDINATOR_METADATA_TASK_LIMIT)
            .filter(|t|t.parent_id.is_none()).take(COORDINATOR_PEER_LIMIT).map(|t|t.id.clone()).collect::<std::collections::BTreeSet<_>>();
        let actual=visible.iter().map(|r|r["task"].as_str().unwrap().to_owned()).collect::<std::collections::BTreeSet<_>>();
        assert_eq!(actual,expected);assert_eq!(actual.len(),COORDINATOR_PEER_LIMIT);
        assert!(peers(&parsed).len()<=COORDINATOR_PEER_LIMIT);
        // A duplicate/stale acknowledgement cannot discard this newer
        // exact prepared frame or advance its observation watermark.
        ack(&env,&pending);let (_,again)=frame(&env)?;assert_eq!(again,data);ack(&env,&delta);
        Ok(())
    }
}

#[cfg(test)]
mod missing_literature_tests {
    use super::*;
    use crate::{study_project::{LiteratureSnapshot,StudyProject},study_tools::StudyToolReview};
    use std::{collections::BTreeSet,fs};
    use serde_json::Value;
    fn data(delivery:&EnvironmentDelivery)->Value{serde_json::from_str(&delivery.data).unwrap()}
    fn missing(d:&Value)->Option<&Value>{d["entries"].as_array()?.iter().find(|v|v["source"]=="missing_literature")}
    #[test]
    fn real_bound_reference_observation_delta_restore_and_compaction()->Result<()>{
        let t=tempfile::tempdir_in(std::env::current_dir()?)?;
        let root=t.path().canonicalize()?;
        let library=root.join("library");let mut lib=litshop_core::Library::open(&library)?;
        let absent=lib.create_with_metadata("Original retained paper",litshop_core::Metadata{doi:Some("10.1234/test".into()),url:Some("https://example.org/paper?token=SECRET".into()),date:Some("2024-02-03".into()),creators:vec!["A. Researcher".into()],..Default::default()})?;
        let deleted=lib.create("Deleted reference")?;
        let foreign=lib.create("Foreign private reference")?;
        let reader=litshop_core::LibraryReader::open(&library)?;
        let p=StudyProject::create(&root.join("studies"),&library,"Research","")?;
        let s=p.link(p.snapshot()?.generation,LiteratureSnapshot::from_manifest(&reader.load(&absent)?)?)?;
        let s=p.link(s.generation,LiteratureSnapshot::from_manifest(&reader.load(&deleted)?)?)?;
        let other=StudyProject::create(&root.join("studies"),&library,"Other","")?;
        other.link(other.snapshot()?.generation,LiteratureSnapshot::from_manifest(&reader.load(&foreign)?)?)?;
        // Real finalized units cease to be accessible or become tombstoned.
        let hold=root.join("held-unit");fs::rename(library.join("units").join(&absent),&hold)?;
        lib.delete(&deleted)?;
        let names=BTreeSet::from(["list_study_references".into(),"get_study_reference".into()]);
        let lease=Arc::new(ResearchSessionLease::new(None,Some(StudyToolReview::prepare(&p,"fixture",&names)?.approve(true)?))?);
        let group=Uuid::parse_str(&s.id)?;
        let task=Uuid::new_v4();
        let mut manager=EnvManager::new(EnvScope::new(group,task,Uuid::new_v4()));
        manager.register(SourceKind::Clock,DisplayMode::Continuous)?;
        manager.register(SourceKind::Usage,DisplayMode::Delta)?;
        manager.register(SourceKind::MissingLiterature,DisplayMode::Delta)?;
        let env=HostEnvironment{root:p.root().into(),project_revision:s.generation,group,task,scheduled:false,files:false,peers:false,literature:true,lease:Some(Arc::downgrade(&lease)),reference_refresh:ReferenceRefresh::disabled(),platform:None,result_guard:Default::default(),
            inner:Arc::new(Mutex::new(Sources{manager,peer_revision:None,file_sequence:0,limited:false,cleanup_paths:Default::default()}))};
        let usage=SessionUsageSnapshot::default();
        let a=env.prepare(&usage)?;let v=data(&a);let row=missing(&v).unwrap();
        assert_eq!(row["snapshot"]["issue_count"],2);
        assert_eq!(row["snapshot"]["issues"][0]["status"],"original_uuid_absent_unresolved");
        assert_eq!(row["snapshot"]["issues"][0]["retained"]["doi"],"10.1234/test");
        assert_eq!(row["snapshot"]["issues"][0]["retained"]["year"],"2024");
        assert_eq!(row["snapshot"]["issues"][0]["retained"]["first_author"],"A. Researcher");
        assert_eq!(row["snapshot"]["issues"][0]["retained"]["url"],"https://example.org/paper");
        assert_eq!(row["snapshot"]["issues"][1]["status"],"deleted");
        assert!(!a.data.contains("Foreign private reference")&&!a.data.contains("SECRET")&&!a.data.contains(&root.to_string_lossy().to_string()));
        let retry=env.prepare(&usage)?;
        assert_eq!(retry.data,a.data);(a.acknowledge)();
        let same=env.prepare(&usage)?;assert!(missing(&data(&same)).is_none());(same.acknowledge)();
        fs::rename(&hold,library.join("units").join(&absent))?;
        let b=env.prepare(&usage)?;
        let v=data(&b);let updated=missing(&v).unwrap();
        assert_eq!(updated["snapshot"]["issue_count"],1);
        assert_eq!(updated["snapshot"]["issues"],serde_json::json!([]));
        assert_eq!(updated["removed_from_projection"],serde_json::json!([s.references[0].id]));
        (b.acknowledge)();
        {
            let mut inner=env.inner.lock().unwrap();let old=inner.manager.scope().clone();
            inner.manager.after_compaction(&old,Uuid::new_v4())?;
        }
        let full=env.prepare(&usage)?;
        let v=data(&full);assert_eq!(v["mode"],"full");assert_eq!(missing(&v).unwrap()["snapshot"]["issue_count"],1);(full.acknowledge)();
        let delta=env.prepare(&usage)?;assert!(missing(&data(&delta)).is_none());(delta.acknowledge)();
        lease.revoke()?;assert!(env.prepare(&usage).is_err());Ok(())
    }
}

#[cfg(all(test,target_os="linux"))]
mod platform_host_tests{
    use super::*;
    use crate::{study_project::StudyProject,study_tools::StudyToolReview,study_workspace_tools::StudyWorkspaceToolReview};
    use std::{fs,collections::BTreeSet};
    #[test]
    fn real_host_refresh_uses_reviewed_workspace_and_delivers_bounded_environment()->Result<()>{
        let t=tempfile::tempdir_in(std::env::current_dir()?)?;
        let root=t.path().canonicalize()?;
        let library=root.join("library");litshop_core::Library::open(&library)?;
        let project=StudyProject::create(&root.join("studies"),&library,"Environment fixture","")?;
        let venv=project.workspace().join(".venv");fs::create_dir(&venv)?;
        fs::write(venv.join("pyvenv.cfg"),b"home = /home/private/FORBIDDEN\nversion = 3.12.7\n")?;
        let w=StudyWorkspaceToolReview::prepare(&project,"fixture",&BTreeSet::from(["read_workspace_file".into(),"list_workspace".into()]))?.approve(true,|_|Ok(false))?;
        let p=StudyToolReview::prepare_scope_only(&project,"fixture")?.approve(true)?;
        let lease=Arc::new(ResearchSessionLease::with_workspace(None,Some(p),Some(w))?);
        assert_eq!(lease.environment_workspace_root()?,Some(project.workspace()));
        let snapshot=project.snapshot()?;
        let group=Uuid::parse_str(&snapshot.id)?;let task=Uuid::new_v4();
        let mut manager=EnvManager::new(EnvScope::new(group,task,Uuid::new_v4()));
        manager.register(SourceKind::Clock,DisplayMode::Continuous)?;
        manager.register(SourceKind::Usage,DisplayMode::Delta)?;
        let platform=PlatformRefresh::new(true);
        for (k,m) in platform.kinds(){manager.register(k,m)?;}
        let env=HostEnvironment{root:project.root().into(),project_revision:snapshot.generation,
            group,task,scheduled:false,files:false,peers:false,literature:false,
            lease:Some(Arc::downgrade(&lease)),reference_refresh:ReferenceRefresh::disabled(),platform:Some(platform),result_guard:Default::default(),
            inner:Arc::new(Mutex::new(Sources{manager,peer_revision:None,file_sequence:0,limited:false,cleanup_paths:Default::default()}))};
        let deadline=Instant::now()+Duration::from_secs(15);
        let mut measured=false;let mut python=false;
        while Instant::now()<deadline{
            let delivery=env.prepare(&SessionUsageSnapshot::default())?;
            assert!(delivery.data.len()<=36*1024);
            assert!(!delivery.data.contains("FORBIDDEN")&&!delivery.data.contains(root.to_string_lossy().as_ref()));
            let v:serde_json::Value=serde_json::from_str(&delivery.data)?;
            for row in v["entries"].as_array().unwrap(){
                if row["source"]=="resources"{
                    if let Some(total)=row["disk"]["total_bytes"].as_u64(){assert!(total>0);measured=true;}
                }
                if row["source"]=="python_environment"&&row.to_string().contains("3.12.7"){
                    assert!(row.to_string().contains(".venv"));python=true;
                }
            }
            (delivery.acknowledge)();
            if measured&&python{break}
            std::thread::sleep(Duration::from_millis(100));
        }
        assert!(measured,"workspace volume sampling did not arrive");
        assert!(python,"actual reviewed venv metadata did not arrive");
        assert!(venv.join("pyvenv.cfg").exists());lease.revoke()?;
        assert!(env.prepare(&SessionUsageSnapshot::default()).is_err());Ok(())
    }
}
