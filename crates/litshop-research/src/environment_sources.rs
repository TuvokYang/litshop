//! Actual host observations. No platform environment reads, filesystem scans or stdout scraping.
//! Every source is scoped to one project revision, actor and epoch. The private registry
//! forwards committed workspace receipt notifications to live authorized subscribers only.
use crate::{environment_awareness::{DisplayMode,EnvManager,EnvScope,Observation,SourceKind},research_session::ResearchSessionLease,study_scheduler::{StudySnapshot,TaskStatus},study_workspace::{MutationKind,MutationReceipt}};
use anyhow::{ensure,Context,Result};
use litshop_plugins::{acp_sessions::{EnvironmentDelivery,SessionManager,SessionUsageSnapshot,TurnEnvironment},agent_telemetry::{CanonicalTokens,CumulativeUsage},turn_transcript::TranscriptScope};
use std::{path::{Path,PathBuf},sync::{Arc,Mutex,OnceLock,Weak},time::{SystemTime,UNIX_EPOCH}};
use uuid::Uuid;

struct Sources {
    manager: EnvManager,
    peer_revision: Option<u64>,
    file_sequence:u64,
    limited:bool,
}
pub struct HostEnvironment {
    root:PathBuf, project_revision:u64, group:Uuid, task:Uuid, scheduled:bool,
    /// File metadata requires a reviewed transaction-list ceiling AND workspace automatic read.
    files:bool, peers:bool, lease:Option<Weak<ResearchSessionLease>>,
    inner:Arc<Mutex<Sources>>,
}
static RECEIPT_READERS:OnceLock<Mutex<Vec<Weak<HostEnvironment>>>>=OnceLock::new();

impl HostEnvironment {
    /// SessionManager checks the exact frozen transcript and actor token again at registration.
    /// The archive/filing label alone never enables project, workspace or execution observations.
    pub fn bind(sessions:&SessionManager,local:&str,root:&Path,scope:&TranscriptScope,
        lease:Option<&Arc<ResearchSessionLease>>,allow_workspace_read:bool)->Result<Arc<Self>> {
        let status=sessions.status(local).context("research actor missing")?;
        let group=Uuid::parse_str(scope.project_id.as_deref().context("missing research group")?)?;
        let task=Uuid::parse_str(scope.task_id.as_deref().unwrap_or(local))?;
        let generation=scope.project_revision.context("missing project revision")?;
        let epoch=Uuid::parse_str(&status.session_epoch)?;
        let project_matches=lease.is_some_and(|l|l.project_root()==Some(root)&&
            l.project_binding()==scope.project_id.as_deref().map(|p|(p,generation)));
        let has=|name:&str|project_matches && lease.is_some_and(|l|l.tool_names().iter().any(|n|n==name));
        let files=allow_workspace_read&&has("list_workspace_transactions");
        let peers=has("list_study_tasks");
        let mut manager=EnvManager::new(EnvScope::new(group,task,epoch));
        manager.register(SourceKind::Clock,DisplayMode::Continuous)?;
        manager.register(SourceKind::Usage,DisplayMode::Delta)?;
        if files{manager.register(SourceKind::FileChange,DisplayMode::Delta)?;}
        if peers{manager.register(SourceKind::PeerTask,DisplayMode::Delta)?;}
        // Reserve both channel slots before a high-fanout schedule can fill the bounded projection.
        let env_scope=manager.scope().clone();
        manager.observe(&env_scope,Observation::Clock{unix_seconds:i64::try_from(SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs())?})?;
        manager.observe(&env_scope,Observation::Usage{context_used:None,context_limit:None,read:None,write:None,cache_read:None,cache_write:None})?;
        let env=Arc::new(Self{root:root.to_owned(),project_revision:generation,group,task,scheduled:scope.task_id.is_some(),files,peers,
            lease:lease.map(Arc::downgrade),inner:Arc::new(Mutex::new(Sources{manager,peer_revision:None,file_sequence:0,limited:false}))});
        if project_matches{if let Some(l)=lease{l.bind_environment_writer(task)?;}}
        sessions.bind_turn_environment(local,&status.session_epoch,scope,env.clone())?;
        if files{
            let mut readers=RECEIPT_READERS.get_or_init(Default::default).lock().map_err(|_|anyhow::anyhow!("environment readers unavailable"))?;
            readers.retain(|r|r.strong_count()>0);readers.push(Arc::downgrade(&env));
        }
        Ok(env)
    }

    pub fn wants_peers(&self)->bool{self.peers}
    /// Already-loaded, owner-scoped scheduler projection. No polling disk or serializing task outputs.
    pub fn observe_schedule(&self,root:&Path,project:&str,generation:u64,snapshot:&StudySnapshot){
        if !self.peers||root!=self.root||Uuid::parse_str(project).ok()!=Some(self.group)||generation!=self.project_revision{return}
        let Ok(mut s)=self.inner.lock()else{return};
        if s.peer_revision.is_some_and(|r|r>=snapshot.revision){return}
        let scope=s.manager.scope().clone();
        // A normal coordinator conversation is anchored at the project root; a scheduled
        // task receives only its siblings. Never expose child/uncle outputs or prompts.
        let parent=if self.scheduled{
            let Some(current)=snapshot.tasks.iter().find(|t|Uuid::parse_str(&t.id).ok()==Some(self.task))else{return};
            current.parent_id.as_deref()
        }else{None};
        for t in snapshot.tasks.iter().filter(|t|t.parent_id.as_deref()==parent){
            let Ok(id)=Uuid::parse_str(&t.id)else{continue};if id==self.task{continue}
            let status=match t.status{
                TaskStatus::Pending=>"pending",TaskStatus::Claimed=>"claimed",TaskStatus::Running=>"running",
                TaskStatus::Succeeded=>"succeeded",TaskStatus::Failed=>"failed",TaskStatus::Cancelled=>"cancelled",
                TaskStatus::Interrupted=>"interrupted",TaskStatus::Invalidated=>"invalidated"};
            if s.manager.observe(&scope,Observation::PeerTaskNamed{group:self.group,task:id,status:status.into(),title:t.title.chars().filter(|c|!c.is_control()).take(128).collect()}).is_err(){s.limited=true;}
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
        if e.files&&e.group==r.project_id&&e.root==root&&e.project_revision==generation&&e.task!=author{
            if let Ok(mut s)=e.inner.lock(){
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
        if self.files||self.peers{ensure!(self.lease.as_ref().and_then(Weak::upgrade).is_some_and(|l|l.is_live()),"environment grant expired");}
        let mut s=self.inner.lock().map_err(|_|anyhow::anyhow!("environment unavailable"))?;
        let scope=s.manager.scope().clone();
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
