//! Actual standalone ACP acceptance actor with normalized durable history.
//! This is NOT a general model/CLI launch service: it exclusively owns a
//! previously nonexistent private fixture containing the compiled-in peer.
//! No network or browser entry, project/DAG, workspace tools, external exe,
//! remote provider authentication, model/profile arguments or resumed session.
use crate::{roots::RootBinding,ReadScope,*};
use anyhow::{ensure,Context,Result};
use litshop_plugins::{
    acp::{AcpEvent,AcpSessionSetup},
    acp_sessions::{SessionManager,SessionPhase,SessionStatus},
    agent_profiles::{AgentProfile,AgentRegistry},
    approval_policy::WorkspaceAccessPolicy,
};
use litshop_research::agent_chat_catalog::{ChatCatalog,ChatHeader,ChatPresence};
use std::{fs,io::{Read,Write},path::{Path,PathBuf},time::{Duration,Instant}};
use uuid::Uuid;
type Wire<T>=std::result::Result<T,RpcError>;
type Phase=IndependentAgentPhase;
type Outcome=IndependentAgentOutcome;
const PREFIX:&str="litshop-independent-agent-fixture-";
const DB:&str="research-chats.sqlite3";
const MAX_TEXT:usize=4096;
const MAX_REPLY:usize=MAX_TEXT+256;
const MAX_TURNS:u64=16;
fn unavailable()->RpcError{RpcError::new(-32130,"Standalone ACP acceptance runtime unavailable")}
fn stale()->RpcError{RpcError::new(-32131,"Standalone conversation or actor changed; reload")}
fn invalid()->RpcError{RpcError::new(-32602,"Invalid standalone ACP request")}
fn id(v:&str)->bool{Uuid::parse_str(v).is_ok_and(|u|u.get_version_num()==4&&u.to_string()==v)}
fn new_id()->String{Uuid::new_v4().to_string()}
// The compiled-in peer emits an immediate, real first text update after
// receiving session/prompt. Merely queueing a SessionManager turn sets
// Running before the ACP worker has dispatched it. Calling cancel during
// that gap currently produces a failed local command, not a peer cancel.
// Use this specific fixture's observable acknowledgement; Close remains
// available throughout. This is NOT a claim about commercial ACP peers.
fn can_stop_fixture(phase:Phase,turn:Option<u64>,observed_text:Option<&str>)->bool{
    phase==Phase::Running&&turn.is_some()&&observed_text.is_some_and(|text|!text.is_empty())
}
fn valid_text(v:&str)->bool{!v.trim().is_empty()&&v.len()<=MAX_TEXT&&!v.chars().any(|c|c.is_control()&&!matches!(c,'\n'|'\r'|'\t'))}
#[cfg(unix)]
fn private_dir(path:&Path)->Result<()>{use std::os::unix::fs::DirBuilderExt;fs::DirBuilder::new().mode(0o700).create(path)?;Ok(())}

struct Fixture{
    root:RootBinding,config:RootBinding,chats:RootBinding,library:RootBinding,
    registry:PathBuf,profile:AgentProfile,program_sha:String,
}
impl Fixture{
    /// Dedicated daemon startup. Isolate all process-local defaults before
    /// constructing any ACP manager, profile or transcript persistence.
    #[cfg(unix)]
    fn create(path:&Path)->Result<Self>{
        let name=path.file_name().and_then(|n|n.to_str()).and_then(|n|n.strip_prefix(PREFIX)).context("Fresh standalone fixture required")?;
        ensure!(id(name),"Standalone fixture requires unique UUID");
        let parent=RootBinding::open(path.parent().context("Fixture parent required")?)?;
        ensure!(parent.path().join(path.file_name().unwrap())==path,"Fixture path must be absolute and canonical");
        private_dir(path)?;parent.verify()?;
        let root=RootBinding::open(path)?;
        for name in ["config","home","data","cache","tmp","chats"]{private_dir(&root.path().join(name))?;}
        let config_dir=root.path().join("config");private_dir(&config_dir.join("litshop"))?;
        let config=RootBinding::open(&config_dir.join("litshop"))?;
        let chats=RootBinding::open(&root.path().join("chats"))?;
        // The existing synthetic fixture uses the same process-local isolation.
        std::env::set_var("XDG_CONFIG_HOME",&config_dir);
        for (key,name) in [("HOME","home"),("USERPROFILE","home"),("XDG_CACHE_HOME","cache"),("XDG_DATA_HOME","data"),("TMPDIR","tmp"),("TMP","tmp"),("TEMP","tmp")]{std::env::set_var(key,root.path().join(name));}
        for key in ["http_proxy","https_proxy","all_proxy","no_proxy","HTTP_PROXY","HTTPS_PROXY","ALL_PROXY","NO_PROXY"]{std::env::remove_var(key);}
        let path=root.path().join("library");drop(litshop_core::Library::open(&path)?);
        let library=RootBinding::open(&path)?;
        let mut profile=AgentProfile::new("Standalone synthetic ACP peer (not a model)".into(),std::env::current_exe()?.canonicalize()?)?;
        profile.args=vec!["--synthetic-acp-peer-v1".into()];profile.timeout_seconds=10;
        ensure!(profile.cwd.is_none()&&profile.environment_refs.is_empty(),"Fixture profile cannot inherit workspace or credentials");
        let program_sha=profile.review()?.sha256().to_owned();
        let registry=config.path().join("agent-profiles.json");
        ensure!(litshop_plugins::agent_profiles::default_registry_path()?==registry,"Fixture registry isolation failed");
        let mut profiles=AgentRegistry::load(&registry)?;profiles.insert(profile.clone())?;profiles.save(&registry)?;
        let fixture=Self{root,config,chats,library,registry,profile,program_sha};fixture.verify()?;Ok(fixture)
    }
    #[cfg(not(unix))]
    fn create(_: &Path)->Result<Self>{anyhow::bail!("Standalone ACP fixture requires accepted private Unix directories")}
    fn verify(&self)->Result<()>{
        self.root.verify()?;self.config.verify()?;self.chats.verify()?;self.library.verify_projection()?;
        for name in [DB,"research-chats.sqlite3-wal","research-chats.sqlite3-shm","research-chats.sqlite3-journal","agent-profiles.json","network-routes.json"]{self.config.verify_optional_plain_file(name)?;}
        ensure!(litshop_plugins::agent_profiles::default_registry_path()?==self.registry&&!self.config.path().join("network-routes.json").exists(),"Fixture config or route changed");
        let registry=AgentRegistry::load(&self.registry)?;
        ensure!(registry.profiles.as_slice()==std::slice::from_ref(&self.profile),"Fixed fixture profile changed");
        Ok(())
    }
    fn db_path(&self)->PathBuf{self.config.path().join(DB)}
    fn header(&self,chat:&str)->Result<ChatHeader>{
        let db=ChatCatalog::open_readonly(&self.db_path())?;
        db.get_header(chat)?.filter(ChatHeader::is_independent).context("Existing standalone conversation required")
    }
    fn check_workspace(&self,db:&ChatCatalog,chat:&str)->Result<PathBuf>{
        let actual=db.independent_workspace(chat)?;
        ensure!(actual==self.chats.path().join(chat).join("workspace"),"Fixture workspace binding changed");
        Ok(actual)
    }
}
struct Actor{
    chat:String,epoch:String,held:ChatPresence,workspace:PathBuf,
    header:ChatHeader,draft:String,policy:Option<WorkspaceAccessPolicy>,
    pending:Option<u64>,partial:String,archive_failed:bool,outcome:Outcome,
}
struct Finished{chat:String,epoch:String,phase:Phase,archive_failed:bool,outcome:Outcome}
#[derive(Clone,PartialEq,Eq)]
struct Fence{chat:String,catalog_revision:u64,epoch:Option<String>,phase:i32,turn:Option<u64>,can_start:bool,can_send:bool,can_stop:bool,can_close:bool,archive_failed:bool}
struct View{token:String,fence:Fence}
pub(crate) struct Runtime{
    fixture:Fixture,active:bool,session:String,sessions:SessionManager,
    actor:Option<Actor>,finished:Option<Finished>,view:Option<View>,
}
impl Runtime{
    fn new(fixture:Fixture)->Self{Self{fixture,active:false,session:new_id(),sessions:SessionManager::new(),actor:None,finished:None,view:None}}
    pub(crate) fn activate(&mut self,host:Option<&HostCapabilities>){self.active=host.is_some_and(|h|h.independent_chat_owner&&h.independent_agent_owner);}
    pub(crate) fn active(&self)->bool{self.active}
    pub(crate) fn session(&self)->&str{if self.active{&self.session}else{""}}
    fn phase(s:&SessionStatus)->Phase{match s.phase{SessionPhase::Opening=>Phase::Opening,SessionPhase::Ready=>Phase::Ready,SessionPhase::Running=>Phase::Running,SessionPhase::Closing=>Phase::Closing,SessionPhase::Closed=>Phase::Closed,SessionPhase::Failed=>Phase::Failed}}
    fn append(fixture:&Fixture,actor:&mut Actor,human:bool,text:String)->Result<()>{
        fixture.verify()?;
        let mut db=ChatCatalog::open(&fixture.db_path())?;
        ensure!(db.get_header(&actor.chat)?.as_ref()==Some(&actor.header),"Standalone catalog changed");
        ensure!(fixture.check_workspace(&db,&actor.chat)?==actor.workspace,"Fixture workspace changed");
        let title=if actor.header.title.is_empty()&&human{text.chars().filter(|c|!c.is_control()).take(32).collect::<String>()}else{actor.header.title.clone()};
        let draft=if human&&actor.draft==text{String::new()}else{actor.draft.clone()};
        let receipt=db.append_held(&actor.held,actor.header.revision,actor.header.message_count,&title,&draft,actor.policy,&[(human,text)])?;
        ensure!(receipt.id==actor.chat&&receipt.project.is_none()&&receipt.message_count==actor.header.message_count+1&&receipt.revision>actor.header.revision,"Invalid normalized append receipt");
        actor.header.revision=receipt.revision;actor.header.message_count=receipt.message_count;actor.header.title=title;actor.draft=draft;
        Ok(())
    }
    fn observe(&mut self)->Result<()>{
        let Some(actor)=self.actor.as_mut()else{return Ok(())};
        // The actor must retain the same normalized record and independent
        // workspace throughout execution. An out-of-band tamper is not a new
        // permission and cannot implicitly rebind the live session.
        let db=ChatCatalog::open_readonly(&self.fixture.db_path())?;
        ensure!(db.get_header(&actor.chat)?.as_ref()==Some(&actor.header)&&self.fixture.check_workspace(&db,&actor.chat)?==actor.workspace,
            "Held standalone catalog or workspace changed");drop(db);
        for update in self.sessions.drain_updates(&actor.chat)?{
            if actor.pending.is_some()&&update.turn==actor.pending{
                if let AcpEvent::AgentText{text}=update.event{
                    if actor.partial.len().saturating_add(text.len())<=MAX_REPLY{actor.partial.push_str(&text);}
                    else{actor.archive_failed=true;}
                }
            }
        }
        // Read again after draining: completion and worker exit may race an
        // earlier status/update snapshot.
        let status=self.sessions.status(&actor.chat).context("Standalone ACP actor disappeared")?;
        ensure!(status.session_epoch==actor.epoch,"Standalone ACP epoch changed");
        if status.transcript_persist_failed||status.telemetry_persist_failed{actor.archive_failed=true;}
        if let Some(turn)=actor.pending{
            if status.completed_turn==Some(turn){
                let saved=self.sessions.last_turn(&actor.chat).filter(|t|t.turn==turn).context("Actual ACP terminal result missing")?;
                actor.pending=None;actor.partial.clear();
                actor.outcome=match saved.result.stop_reason.as_str(){"end_turn"=>Outcome::Completed,"cancelled"=>Outcome::Cancelled,"cancelled_before_dispatch"=>Outcome::CancelledBeforeDispatch,_=>Outcome::Failed};
                // Only actual bounded guarded response, no invented failure
                // or completion text. Never append an orphan assistant if the
                // admitted user-message append failed.
                if !saved.result.text.is_empty()&&!actor.archive_failed{
                    if saved.result.text.len()>MAX_REPLY||self.sessions.result_guard().check_bytes(saved.result.text.as_bytes()).is_err()||Self::append(&self.fixture,actor,false,saved.result.text).is_err(){actor.archive_failed=true;}
                }
            }else if matches!(status.phase,SessionPhase::Closed|SessionPhase::Failed){
                actor.pending=None;actor.partial.clear();actor.outcome=Outcome::Interrupted;
            }
        }
        if actor.archive_failed&&!matches!(status.phase,SessionPhase::Closed|SessionPhase::Failed|SessionPhase::Closing){let _=self.sessions.close(&actor.chat);}
        if actor.pending.is_none()&&self.sessions.worker_reaped(&actor.chat,&actor.epoch){
            self.sessions.forget_closed(&actor.chat)?;
            let actor=self.actor.take().expect("actor observed");
            let phase=if status.phase==SessionPhase::Failed{Phase::Failed}else{Phase::Closed};
            self.finished=Some(Finished{chat:actor.chat,epoch:actor.epoch,phase,archive_failed:actor.archive_failed,outcome:actor.outcome});
        }
        Ok(())
    }
    fn guard(&mut self,session:&str)->Wire<()>{
        if !self.active||session!=self.session{return Err(unavailable())}
        if self.fixture.verify().and_then(|()|self.observe()).is_err(){self.active=false;self.view=None;let _=self.shutdown();return Err(unavailable())}
        Ok(())
    }
    fn projection(&self,chat:&str,view_id:String)->Wire<IndependentAgentStatus>{
        if !id(chat){return Err(invalid())}
        let header=self.fixture.header(chat).map_err(|_|stale())?;
        let db=ChatCatalog::open_readonly(&self.fixture.db_path()).map_err(|_|unavailable())?;
        let ready=self.fixture.check_workspace(&db,chat).is_ok();
        let actor=self.actor.as_ref().filter(|a|a.chat==chat);
        let finished=self.finished.as_ref().filter(|a|a.chat==chat);
        let (phase,epoch,active_turn,active_agent_text,archive_failed,outcome,can_close,worker_reaped,capacity)=if let Some(a)=actor{
            let s=self.sessions.status(chat).ok_or_else(unavailable)?;
            if s.session_epoch!=a.epoch||a.header!=header{return Err(stale())}
            let phase=Self::phase(&s);
            let active_turn=a.pending.filter(|t|s.active_turn==Some(*t));
            (phase,Some(a.epoch.clone()),active_turn,(!a.partial.is_empty()&&active_turn.is_some()).then(||a.partial.clone()),
                a.archive_failed,a.outcome,!matches!(phase,Phase::Closing|Phase::Closed|Phase::Failed),false,
                a.pending.is_none()&&s.started_turn_count.unwrap_or(MAX_TURNS)<MAX_TURNS)
        }else if let Some(f)=finished{
            (f.phase,Some(f.epoch.clone()),None,None,f.archive_failed,f.outcome,false,true,false)
        }else{(Phase::Disconnected,None,None,None,false,Outcome::Unspecified,false,true,false)};
        let can_stop=can_stop_fixture(phase,active_turn,active_agent_text.as_deref());
        Ok(IndependentAgentStatus{
            owner_session:self.session.clone(),view_id,chat_id:chat.into(),catalog_revision:header.revision,message_count:header.message_count.try_into().map_err(|_|unavailable())?,
            phase:phase as i32,session_epoch:epoch,active_turn,active_agent_text,
            can_start:ready&&self.actor.is_none()&&!archive_failed,
            can_send:ready&&phase==Phase::Ready&&capacity&&!archive_failed&&header.message_count<=8190,
            can_stop,can_close,
            archive_failed,last_outcome:outcome as i32,worker_reaped,
        })
    }
    fn fence(s:&IndependentAgentStatus)->Fence{Fence{chat:s.chat_id.clone(),catalog_revision:s.catalog_revision,epoch:s.session_epoch.clone(),phase:s.phase,turn:s.active_turn,can_start:s.can_start,can_send:s.can_send,can_stop:s.can_stop,can_close:s.can_close,archive_failed:s.archive_failed}}
    pub(crate) fn status(&mut self,req:IndependentAgentStatusRequest)->Wire<IndependentAgentStatus>{
        self.guard(&req.owner_session)?;
        let status=self.projection(&req.chat_id,new_id())?;
        self.view=Some(View{token:status.view_id.clone(),fence:Self::fence(&status)});
        Ok(status)
    }
    fn start(&mut self,chat:&str,revision:u64)->Result<()>{
        self.fixture.verify()?;ensure!(self.actor.is_none(),"Another ordinary actor is still open");
        let db=ChatCatalog::open(&self.fixture.db_path())?;let held=db.hold(chat)?;
        let header=db.get_header(chat)?.filter(|r|r.is_independent()&&r.revision==revision).context("Standalone conversation changed")?;
        let workspace=self.fixture.check_workspace(&db,chat)?;
        let body=db.get(chat)?.context("Standalone conversation missing")?.body;
        let launch=self.fixture.profile.review()?;
        ensure!(launch.sha256()==self.fixture.program_sha&&launch.cwd().is_none()&&launch.program()==self.fixture.profile.program.as_path(),"Fixed compiled peer changed");
        // Deliberately a fresh ACP session; saved display history is NOT
        // silently injected into the fixture peer or claimed resumed.
        let setup=AcpSessionSetup::default().for_independent_chat(chat)?;
        self.sessions.open_new_with_setup(chat.into(),launch,vec![],setup,true,|_|None)?;
        let epoch=self.sessions.status(chat).context("Standalone session did not append actor")?.session_epoch;
        self.finished=None;self.actor=Some(Actor{chat:chat.into(),epoch,held,workspace,header,draft:body.draft,policy:body.workspace_policy,
            pending:None,partial:String::new(),archive_failed:false,outcome:Outcome::Unspecified});
        Ok(())
    }
    pub(crate) fn control(&mut self,req:IndependentAgentControlRequest)->Wire<IndependentAgentControlResult>{
        self.guard(&req.owner_session)?;
        let view=self.view.take().ok_or_else(stale)?;
        let now=self.projection(&req.chat_id,req.view_id.clone())?;
        if req.view_id!=view.token||Self::fence(&now)!=view.fence||req.expected_catalog_revision!=now.catalog_revision||req.session_epoch!=now.session_epoch||req.active_turn!=now.active_turn{return Err(stale())}
        let op=IndependentAgentOperation::try_from(req.operation).map_err(|_|invalid())?;
        let mut admitted=None;let mut persisted=!now.archive_failed;
        match op{
            IndependentAgentOperation::Start if now.can_start&&req.text.is_none()=>self.start(&req.chat_id,now.catalog_revision).map_err(|_|unavailable())?,
            IndependentAgentOperation::Send if now.can_send=>{
                let input=req.text.filter(|v|valid_text(v)).ok_or_else(invalid)?;
                let text=self.sessions.result_guard().project_prompt(&input).map_err(|_|invalid())?;
                if !valid_text(&text){return Err(invalid())}
                let actor=self.actor.as_mut().ok_or_else(stale)?;
                let turn=self.sessions.send(&actor.chat,text.clone(),true).map_err(|_|stale())?;
                actor.pending=Some(turn);actor.partial.clear();actor.outcome=Outcome::Unspecified;admitted=Some(turn);
                // Transport admission and SQLite append are different commit
                // boundaries. Report an actual admitted turn even on append
                // failure, revoke/close, and never automatically replay.
                if Self::append(&self.fixture,actor,true,text).is_err(){actor.archive_failed=true;persisted=false;let _=self.sessions.close(&actor.chat);}
            },
            IndependentAgentOperation::Stop if now.can_stop&&req.text.is_none()=>{let actor=self.actor.as_ref().ok_or_else(stale)?;self.sessions.cancel(&actor.chat,req.active_turn.ok_or_else(stale)?).map_err(|_|stale())?;},
            IndependentAgentOperation::Close if now.can_close&&req.text.is_none()=>{let actor=self.actor.as_ref().ok_or_else(stale)?;self.sessions.close(&actor.chat).map_err(|_|unavailable())?;},
            _=>return Err(invalid()),
        }
        Ok(IndependentAgentControlResult{accepted:true,admitted_turn:admitted,history_persisted:persisted})
    }
    pub(crate) fn shutdown(&mut self)->Result<()>{
        let Some(a)=self.actor.as_ref()else{return Ok(())};let chat=a.chat.clone();let epoch=a.epoch.clone();
        self.sessions.close(&chat)?;
        let until=Instant::now()+Duration::from_secs(8);
        let mut failed=false;
        while self.actor.is_some(){
            let observed=self.fixture.verify().and_then(|()|self.observe()).is_ok();
            if !observed{failed=true;}
            if self.actor.is_none(){break;}
            // Only abandon unresolved persistence after a verified failure.
            // Otherwise another poll consumes the final actual result before
            // reaping, including when close/EOF overlaps the terminal update.
            if !observed&&self.sessions.worker_reaped(&chat,&epoch){
                self.sessions.forget_closed(&chat)?;self.actor.take();break;
            }
            ensure!(Instant::now()<until,"Fixture ACP reaping did not complete");
            std::thread::sleep(Duration::from_millis(20));
        }
        ensure!(!failed,"Fixture close was not durably observed");Ok(())
    }
}
impl Drop for Runtime{fn drop(&mut self){let _=self.shutdown();}}

// Dedicated startup before any default registry access. No real library
// adoption, no server/listener, no production profile launch.
pub fn serve_independent_agent_fixture(path:&Path,input:impl Read,output:impl Write)->Result<()>{
    let fixture=Fixture::create(path)?;
    let mut scope=ReadScope::open(fixture.library.path(),None)?.with_reviewed_independent_chat_root(fixture.config.path(),Some(fixture.chats.path()))?;
    scope.independent_agent=Some(Runtime::new(fixture));
    crate::serve(scope,input,output)
}

#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn stop_requires_peer_observation_not_local_queue_admission(){
        assert!(!can_stop_fixture(Phase::Running,Some(1),None));
        assert!(!can_stop_fixture(Phase::Running,Some(1),Some("")));
        assert!(!can_stop_fixture(Phase::Ready,Some(1),Some("actual peer text")));
        assert!(!can_stop_fixture(Phase::Running,None,Some("actual peer text")));
        assert!(can_stop_fixture(Phase::Running,Some(1),Some("actual peer text")));
    }
}
