//! Explicit, isolated local ACP acceptance runtime. Never opens a selected
//! personal library or provider configuration. Owns one fresh project, one
//! fixed compiled peer, one coordinator actor and its real scheduler writer.
//! No arbitrary executable, argv, role, tool, remote auth or file/command RPC.
use crate::{roots::RootBinding, ReadScope, *};
use anyhow::{ensure, Context, Result};
use litshop_plugins::{acp::AcpEvent,acp_sessions::{SessionManager,SessionPhase,SessionStatus},agent_profiles::{AgentProfile,AgentRegistry}};
use litshop_research::{study_project::{StudyProject,StudySnapshot,StudyAgentRole,StudyAgentBinding},study_scheduler::{MainCoordinatorSession,MainSessionReview,MainWorkflowSelection,StudyStore}};
use std::{fs,io::{Read,Write},path::{Path,PathBuf},time::{Duration,Instant}};

const PREFIX:&str="litshop-agent-session-fixture-";
const MAX_TURNS:u64=16;
const MAX_TEXT:usize=4096;
const MAX_REPLY:usize=MAX_TEXT+256;
type Wire<T>=std::result::Result<T,RpcError>;
fn unavailable()->RpcError{RpcError::new(-32100,"Synthetic ACP acceptance mode unavailable")}
fn stale()->RpcError{RpcError::new(-32101,"Synthetic actor or review changed; refresh")}
fn invalid()->RpcError{RpcError::new(-32602,"Invalid synthetic ACP request")}
fn new_id()->String{uuid::Uuid::new_v4().to_string()}
fn valid_id(v:&str)->bool{uuid::Uuid::parse_str(v).is_ok_and(|u|u.get_version_num()==4&&u.to_string()==v)}
fn valid_text(v:&str)->bool{!v.trim().is_empty()&&v.len()<=MAX_TEXT&&!v.chars().any(|c|c.is_control()&&!matches!(c,'\n'|'\r'|'\t'))}

#[cfg(unix)]
fn private_dir(path:&Path)->Result<()>{
    use std::os::unix::fs::DirBuilderExt;
    fs::DirBuilder::new().mode(0o700).create(path)?;Ok(())
}
#[cfg(not(unix))]
fn private_dir(_:&Path)->Result<()>{anyhow::bail!("Synthetic acceptance root needs a verified private-directory backend")}
struct Fixture{
    root:RootBinding,config:RootBinding,library:PathBuf,studies:RootBinding,
    project:StudyProject,project_snapshot:StudySnapshot,profile:AgentProfile,binding:StudyAgentBinding,
    registry:PathBuf,program_sha:String,store:StudyStore,
}
impl Fixture{
    /// Called exclusively at dedicated daemon startup, before any worker or
    /// ordinary configuration/library access. Creates only a new child of an
    /// explicit real local parent; refuses all existing roots, including an
    /// empty directory or a previous fixture. Isolates process-local defaults
    /// used by the existing ACP profile, telemetry and transcript machinery.
    #[cfg(unix)]
    fn create(path:&Path)->Result<Self>{
        let name=path.file_name().and_then(|n|n.to_str()).and_then(|n|n.strip_prefix(PREFIX)).context("Explicit new synthetic fixture name required")?;
        ensure!(valid_id(name),"Synthetic fixture requires a fresh UUID");
        let parent=RootBinding::open(path.parent().context("Synthetic fixture parent required")?)?;
        ensure!(path.is_absolute()&&parent.path().join(path.file_name().unwrap())==path,"Synthetic fixture must use canonical absolute path");
        private_dir(path)?;parent.verify()?;
        let root=RootBinding::open(path)?;
        for name in ["config","home","data","cache","tmp","studies"]{private_dir(root.path().join(name).as_path())?;}
        let config_dir=root.path().join("config");
        private_dir(&config_dir.join("litshop"))?;
        let config=RootBinding::open(&config_dir.join("litshop"))?;
        // This process is the dedicated synthetic daemon. Never invoke this
        // startup path from a multithreaded/general application owner. All
        // child state/archives remain in this freshly created fixture.
        std::env::set_var("XDG_CONFIG_HOME",&config_dir);
        std::env::set_var("HOME",root.path().join("home"));
        std::env::set_var("USERPROFILE",root.path().join("home"));
        std::env::set_var("XDG_CACHE_HOME",root.path().join("cache"));
        std::env::set_var("XDG_DATA_HOME",root.path().join("data"));
        std::env::set_var("TMPDIR",root.path().join("tmp"));
        std::env::set_var("TEMP",root.path().join("tmp"));std::env::set_var("TMP",root.path().join("tmp"));
        for key in ["http_proxy","https_proxy","all_proxy","no_proxy","HTTP_PROXY","HTTPS_PROXY","ALL_PROXY","NO_PROXY"]{std::env::remove_var(key);}
        let library=root.path().join("library");drop(litshop_core::Library::open(&library)?);
        let studies=root.path().join("studies");
        let project=StudyProject::create(&studies,&library,"Synthetic ACP acceptance","Generated empty local fixture; no model or research evidence")?;
        let schedule=project.root().join("schedule");private_dir(&schedule)?;
        let store=StudyStore::create(&schedule,"Synthetic ACP acceptance","One controlled local Coordinator")?;
        // No external program, interpreter, script or user-controlled argv.
        // This very daemon executable implements the compiled peer mode.
        let program=std::env::current_exe()?.canonicalize()?;
        let mut profile=AgentProfile::new("Synthetic ACP peer (not a model)".into(),program)?;
        profile.args=vec!["--synthetic-acp-peer-v1".into()];profile.timeout_seconds=10;
        let launch=profile.review()?;let program_sha=launch.sha256().to_owned();
        let registry=config_dir.join("litshop/agent-profiles.json");
        ensure!(litshop_plugins::agent_profiles::default_registry_path()?==registry,"Synthetic device registry isolation failed");
        let mut catalog=AgentRegistry::load(&registry)?;catalog.insert(profile.clone())?;catalog.save(&registry)?;
        let snapshot=project.snapshot()?;
        let project_snapshot=project.declare_agent(snapshot.generation,StudyAgentRole::Coordinator,"Synthetic Coordinator",&profile.id,&profile.name)?;
        let binding=project_snapshot.agent_bindings.iter().find(|b|b.role==StudyAgentRole::Coordinator).context("Synthetic Coordinator binding missing")?.clone();
        root.verify()?;config.verify()?;
        let studies=RootBinding::open(&studies)?;
        Ok(Self{root,config,library,studies,project,project_snapshot,profile,binding,registry,program_sha,store})
    }
    #[cfg(not(unix))]
    fn create(_:&Path)->Result<Self>{anyhow::bail!("Synthetic ACP acceptance fixture requires verified Unix private-directory creation")}
    fn verify(&self)->Result<()>{
        self.root.verify()?;self.config.verify()?;self.studies.verify()?;
        ensure!(litshop_plugins::agent_profiles::default_registry_path()?==self.registry,"Synthetic registry root changed");
        self.config.verify_optional_plain_file("agent-profiles.json")?;
        self.config.verify_optional_plain_file("network-routes.json")?;
        // The fixture never installs proxy routes. A modified config must
        // not introduce a new network destination or an ambient provider.
        ensure!(!self.config.path().join("network-routes.json").exists(),"Synthetic proxy configuration changed");
        
        let catalog=AgentRegistry::load(&self.registry)?;
        ensure!(catalog.profiles.as_slice()==std::slice::from_ref(&self.profile),"Fixed synthetic profile changed");
        ensure!(self.project.is_agent_binding_current(&self.project_snapshot.id,self.project_snapshot.generation,&self.binding),"Synthetic project binding changed");
        Ok(())
    }
}

pub(crate) struct SyntheticAgentRuntime{
    fixture:Fixture,
    active:bool,session:String,view:Option<SyntheticAgentStatus>,
    sessions:SessionManager,actor:Option<MainCoordinatorSession>,
    last_status:Option<SessionStatus>,history:Vec<SyntheticAgentTurn>,history_truncated:bool,
    user:Option<(u64,String)>,partial:Option<(u64,String)>,
}
impl SyntheticAgentRuntime{
    fn new(fixture:Fixture)->Self{Self{fixture,active:false,session:new_id(),view:None,sessions:SessionManager::new(),actor:None,last_status:None,history:vec![],history_truncated:false,user:None,partial:None}}
    pub(crate) fn activate(&mut self,host:Option<&HostCapabilities>){self.active=host.is_some_and(|h|h.synthetic_agent_owner);}
    pub(crate) fn active(&self)->bool{self.active}
    pub(crate) fn session(&self)->&str{if self.active{&self.session}else{""}}
    fn collect(&mut self)->Result<()>{
        let Some(actor)=&self.actor else{return Ok(())};
        if actor.finished(){return Ok(())}
        let Some(status)=actor.status(&self.sessions) else{anyhow::bail!("Synthetic actor unavailable")};
        // No remote IDs, paths, raw provider diagnostics, tools or secrets.
        if status.remote_id.is_some(){
            let history=self.sessions.history(actor.id())?;
            ensure!(history.turns.len()<=MAX_TURNS as usize,"Synthetic history exceeded bound");
            let mut rows=vec![];
            for turn in history.turns{
                ensure!(valid_text(&turn.user_text)&&turn.result.text.len()<=MAX_REPLY&&turn.result.stop_reason.len()<=64,"Synthetic history bounds");
                rows.push(SyntheticAgentTurn{turn:turn.turn,user_text:turn.user_text,agent_text:turn.result.text,stop_reason:turn.result.stop_reason});
            }
            self.history=rows;self.history_truncated=history.truncated;
        }
        for update in self.sessions.drain_updates(actor.id())?{
            if let (Some(turn),AcpEvent::AgentText{text})=(update.turn,update.event){
                if status.active_turn!=Some(turn){continue} // terminal history already owns the full answer
                let partial=self.partial.get_or_insert((turn,String::new()));
                if partial.0!=turn{*partial=(turn,String::new());}
                ensure!(partial.1.len()+text.len()<=MAX_REPLY,"Synthetic stream exceeded bound");
                partial.1.push_str(&text);
            }
        }
        if status.active_turn.is_none(){self.user=None;self.partial=None;}
        self.last_status=Some(status);Ok(())
    }
    fn refresh(&mut self)->Result<()>{
        self.fixture.verify()?;
        self.collect()?;
        if let Some(actor)=self.actor.as_mut(){actor.poll(&mut self.fixture.store,&mut self.sessions)?;}
        self.collect()
    }
    fn guard(&mut self,session:&str)->Wire<()>{
        if !self.active||session!=self.session{return Err(unavailable())}
        if self.refresh().is_err(){self.active=false;self.view=None;let _=self.shutdown();return Err(unavailable())}
        Ok(())
    }
    fn projection(&self,view_id:String)->SyntheticAgentStatus{
        let finished=self.actor.as_ref().is_some_and(MainCoordinatorSession::finished);
        let (phase,epoch,revision,active,complete,archive_failed,started)=match &self.last_status{
            Some(s)=>{
                let phase=match s.phase{
                    SessionPhase::Opening=>SyntheticAgentPhase::Opening,SessionPhase::Ready=>SyntheticAgentPhase::Ready,
                    SessionPhase::Running=>SyntheticAgentPhase::Running,SessionPhase::Closing=>SyntheticAgentPhase::Closing,
                    SessionPhase::Closed=>SyntheticAgentPhase::Closed,SessionPhase::Failed=>SyntheticAgentPhase::Failed,
                };
                (if finished&&phase!=SyntheticAgentPhase::Failed{SyntheticAgentPhase::Closed}else{phase},Some(s.session_epoch.clone()),s.runtime_revision,
                    if finished{None}else{s.active_turn},s.completed_turn,s.transcript_persist_failed||s.telemetry_persist_failed,s.started_turn_count.unwrap_or(MAX_TURNS))
            },
            None=>(if self.actor.is_some(){SyntheticAgentPhase::Opening}else{SyntheticAgentPhase::Disconnected},None,0,None,None,false,0),
        };
        SyntheticAgentStatus{owner_session:self.session.clone(),view_id,project_id:self.fixture.project_snapshot.id.clone(),
            project_generation:self.fixture.project_snapshot.generation,profile_id:self.fixture.profile.id.clone(),profile_name:self.fixture.profile.name.clone(),
            phase:phase as i32,conversation_id:self.actor.as_ref().map(|a|a.id().to_owned()),session_epoch:epoch,runtime_revision:revision,active_turn:active,completed_turn:complete,
            history:self.history.clone(),active_user_text:self.user.as_ref().filter(|(turn,_)|Some(*turn)==active).map(|(_,text)|text.clone()),
            active_agent_text:self.partial.as_ref().filter(|(turn,text)|Some(*turn)==active&&!text.is_empty()).map(|(_,text)|text.clone()),can_send:phase==SyntheticAgentPhase::Ready&&started<MAX_TURNS&&!archive_failed,
            can_stop:phase==SyntheticAgentPhase::Running&&active.is_some(),history_truncated:self.history_truncated,archive_failed,worker_reaped:finished}
    }
    pub(crate) fn status(&mut self,req:SyntheticAgentStatusRequest)->Wire<SyntheticAgentStatus>{
        self.guard(&req.owner_session)?;
        let view=self.projection(new_id());self.view=Some(view.clone());Ok(view)
    }
    fn same_scope(req:&SyntheticAgentControlRequest,v:&SyntheticAgentStatus)->bool{
        req.owner_session==v.owner_session&&req.view_id==v.view_id&&req.project_id==v.project_id&&req.project_generation==v.project_generation&&
        req.conversation_id==v.conversation_id&&req.session_epoch==v.session_epoch&&req.runtime_revision==v.runtime_revision&&req.active_turn==v.active_turn
    }
    fn connect(&mut self)->Result<()>{
        ensure!(self.actor.is_none(),"Synthetic actor already created");self.fixture.verify()?;
        let review=MainSessionReview::prepare(&self.fixture.store,&self.fixture.project,&self.fixture.project_snapshot,&self.fixture.registry,&self.fixture.binding.id,MainWorkflowSelection::none())?;
        ensure!(review.profile()==&self.fixture.profile&&review.binding()==&self.fixture.binding&&review.tools().is_empty(),"Unexpected synthetic profile/tool selection");
        // Check the digest of the actual launch being reserved, not separate
        // full-file hashes of the same executable before and after review.
        // The worker still reverifies the reviewed launch before spawning.
        ensure!(review.launch().sha256()==self.fixture.program_sha,"Fixed peer executable changed");
        let actor=MainCoordinatorSession::start(&mut self.fixture.store,&mut self.sessions,review,true)?;
        self.actor=Some(actor);Ok(())
    }
    pub(crate) fn control(&mut self,req:SyntheticAgentControlRequest)->Wire<SyntheticAgentControlResult>{
        self.guard(&req.owner_session)?;
        let old=self.view.take().ok_or_else(stale)?;
        if !Self::same_scope(&req,&old)||!Self::same_scope(&req,&self.projection(old.view_id.clone())){return Err(stale())}
        let op=SyntheticAgentOperation::try_from(req.operation).map_err(|_|invalid())?;
        let mut admitted=None;
        match op{
            SyntheticAgentOperation::Connect if req.text.is_none()&&self.actor.is_none()=>self.connect().map_err(|_|unavailable())?,
            SyntheticAgentOperation::Send if old.can_send=>{
                let text=req.text.filter(|v|valid_text(v)).ok_or_else(invalid)?;
                let actor=self.actor.as_ref().ok_or_else(unavailable)?;
                let turn=actor.send(&self.sessions,text.clone(),true).map_err(|_|stale())?;
                // Do not project an empty response as received ACP text. Only a
                // real SessionUpdate can populate partial.
                self.user=Some((turn,text));self.partial=None;admitted=Some(turn);
            },
            SyntheticAgentOperation::Stop if req.text.is_none()&&old.can_stop=>{
                let actor=self.actor.as_ref().ok_or_else(stale)?;
                self.sessions.cancel(actor.id(),req.active_turn.ok_or_else(stale)?).map_err(|_|stale())?;
            },
            SyntheticAgentOperation::Close if req.text.is_none()&&self.actor.as_ref().is_some_and(|a|!a.finished())=>{
                self.actor.as_mut().unwrap().close(&self.sessions).map_err(|_|unavailable())?;
            },
            _=>return Err(invalid()),
        }
        Ok(SyntheticAgentControlResult{accepted:true,admitted_turn:admitted})
    }
    pub(crate) fn shutdown(&mut self)->Result<()>{
        let Some(actor)=self.actor.as_mut() else{return Ok(())};
        if actor.finished(){return Ok(())}
        actor.close(&self.sessions)?;
        let deadline=Instant::now()+Duration::from_secs(8);
        loop{
            let _=self.collect();
            let actor=self.actor.as_mut().unwrap();
            match actor.poll(&mut self.fixture.store,&mut self.sessions){
                Ok(_) if actor.finished()=>return Ok(()),
                Ok(_)=>{},
                Err(e)=>{
                    // Even if the synthetic project itself was tampered
                    // with, don't leave a live child or claim journal close.
                    if let Some(s)=actor.status(&self.sessions){
                        if self.sessions.worker_reaped(actor.id(),&s.session_epoch){self.sessions.forget_closed(actor.id())?;return Err(e)}
                    }
                },
            }
            ensure!(Instant::now()<deadline,"Synthetic ACP cleanup did not complete");
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}
impl Drop for SyntheticAgentRuntime{fn drop(&mut self){let _=self.shutdown();}}

/// Dedicated daemon startup only. The existing framed application server
/// exposes this authority solely for this fresh fixture; never on ordinary
/// library, settings, MCP or mutation mode. No listener is opened.
#[doc(hidden)]
pub fn serve_synthetic_agent_fixture(path:&Path,input:impl Read,output:impl Write)->Result<()>{
    let fixture=Fixture::create(path)?;
    // The fixture's actual project, scheduler and archive belong solely to
    // the fixed synthetic runtime. Do not also attach ordinary research
    // read/progress/history/evidence/handoff authority. A separately opened
    // ordinary read daemon may inspect the reaped fixture afterwards.
    let mut scope=ReadScope::open(&fixture.library,None)?;
    scope.synthetic_agent=Some(SyntheticAgentRuntime::new(fixture));
    crate::serve(scope,input,output)
}
