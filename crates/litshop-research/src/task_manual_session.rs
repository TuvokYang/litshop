//! Owner-manual continuation of a terminal Task, not a scheduler attempt.
//! A fresh, explicitly reviewed trusted-process ACP actor gets no old
//! transcript, workspace/literature tools, project task scope or secrets.
//! The old task/attempt remains immutable and is displayed with this extension.
//! Native owner port only; do not expose launch authority to browser/Agent.
use anyhow::{ensure,Context,Result};
use crate::{
    agent_chat_catalog::{ChatMessageCursor,ChatMessagePage,ChatPresence,ManualCatalog,
        ManualChatHeader,ManualEpochReceipt,ManualTaskSource,ManualTurnReceipt,
        MAX_CHAT_RECORD_BYTES,MAX_CHAT_RECORD_MESSAGES,MAX_CHAT_MESSAGE_BYTES},
    study_project::{StudyProject,StudySnapshot},
    study_scheduler::{StudyScheduleBinding,ProgressCapture,TaskStatus},
};
use litshop_plugins::{
    acp::{AcpAuthMethod,AcpEvent,AcpSessionSetup},acp_sessions::{SessionManager,SessionPhase},
    agent_profiles::{AgentLaunchReview,AgentRegistry,ProfileChoice,ProfileUseLease,default_registry_path},
    execution_result_guard::ResultGuard,
    turn_telemetry::TurnTelemetryStore,turn_transcript::TurnTranscriptStore,
};
use std::{path::PathBuf,sync::{Arc,Mutex,atomic::{AtomicBool,Ordering}},time::{Duration,Instant}};
use uuid::Uuid;

fn terminal(status:TaskStatus)->bool{
    matches!(status,TaskStatus::Succeeded|TaskStatus::Failed|TaskStatus::Cancelled|TaskStatus::Interrupted|TaskStatus::Invalidated)
}
fn source_from(project:&StudySnapshot,capture:&ProgressCapture,task:&str,rev:u64)->Result<ManualTaskSource>{
    let t=capture.dashboard.schedule.tasks.iter().find(|t|t.id==task&&t.revision==rev).context("Terminal task revision changed")?;
    ensure!(terminal(t.status)&&t.active_run.is_none(),"Task is not terminal");
    let timeline=capture.dashboard.timelines.get(task).context("Task history missing")?;
    let attempt=timeline.last_run.as_ref().map(|id|capture.attempts.iter().find(|a|a.task_id==task&&a.attempt_id==*id).context("Terminal attempt missing")).transpose()?;
    Ok(ManualTaskSource{project_id:project.id.clone(),project_generation:project.generation,task_id:task.into(),
        task_revision:rev,status:t.status,attempt_id:attempt.map(|a|a.attempt_id.clone()),
        attempt_claim_revision:attempt.map(|a|a.claim_revision),source_epoch:None})
}
fn verified_source(project:&StudyProject,snapshot:&StudySnapshot,binding:&StudyScheduleBinding,capture:&ProgressCapture,task:&str,rev:u64)->Result<ManualTaskSource>{
    let mut source=source_from(snapshot,capture,task,rev)?;
    if let Some(attempt)=capture.attempts.iter().find(|a|Some(&a.attempt_id)==source.attempt_id.as_ref()&&a.task_id==task){
        let completion=binding.task_completion(attempt,&capture.stamp)?;
        // Portable, exact verified history first; otherwise only device real
        // archive receipts. Missing archive leaves source_epoch explicitly absent.
        let page=crate::archive_history::portable_task_page(project,attempt,completion.clone(),None,1)?;
        let page=match page{Some(p)=>p,None=>crate::task_history::TaskHistory::new(&snapshot.id,snapshot.generation,attempt.clone(),
            (||Ok((TurnTelemetryStore::device_existing()?,TurnTranscriptStore::device_existing()?)))(),completion).page(None,1)?};
        source.source_epoch=page.session_epoch;
    }
    ensure!(binding.progress_head_matches(&capture.stamp)?&&project.try_snapshot()?==*snapshot,"Terminal source changed");
    Ok(source)
}
fn same_source(left:&ManualTaskSource,right:&ManualTaskSource)->bool{
    let mut left=left.clone();let mut right=right.clone();
    left.source_epoch=None;right.source_epoch=None;left==right
}
struct Authority {
    project:StudyProject,snapshot:StudySnapshot,binding:StudyScheduleBinding,
    source:ManualTaskSource,head:Mutex<(u64,String)>,live:AtomicBool,
}
impl Authority{
    fn current(&self)->bool{
        self.live.load(Ordering::Acquire)&&(||->Result<()>{
            ensure!(self.project.try_snapshot()?==self.snapshot,"Manual project changed");
            let mut head=self.head.lock().map_err(|_|anyhow::anyhow!("Manual source unavailable"))?;
            if !self.binding.progress_head_matches(&head)? {
                let capture=self.binding.capture_progress()?;
                let now=source_from(&self.snapshot,&capture,&self.source.task_id,self.source.task_revision)?;
                ensure!(same_source(&now,&self.source)&&self.binding.progress_head_matches(&capture.stamp)?,"Terminal task changed");
                *head=capture.stamp;
            }
            Ok(())
        })().is_ok()
    }
    fn revoke(&self){self.live.store(false,Ordering::Release);}
}
/// Read-only manual history alongside the original TaskHistory. Does not
/// open a live session, recover an abandoned scheduler task or load all text.
pub struct TaskManualHistory{project:StudyProject}
impl TaskManualHistory{
    pub fn open(project:&StudyProject)->Result<Self>{project.revalidate()?;Ok(Self{project:project.clone()})}
    pub fn list(&self,task_id:&str,offset:u64,limit:usize)->Result<Vec<ManualChatHeader>>{
        let snapshot=self.project.try_snapshot()?;
        match ManualCatalog::open_existing(&self.project,&snapshot)?{Some(db)=>db.list(task_id,offset,limit),None=>Ok(vec![])}
    }
    pub fn page(&self,id:&str,revision:u64,cursor:ChatMessageCursor,limit:usize)->Result<Option<ChatMessagePage>>{
        let snapshot=self.project.try_snapshot()?;
        match ManualCatalog::open_existing(&self.project,&snapshot)?{Some(db)=>db.page(id,revision,cursor,limit),None=>Ok(None)}
    }
    pub fn epochs(&self,id:&str,limit:usize)->Result<Vec<ManualEpochReceipt>>{
        let snapshot=self.project.try_snapshot()?;
        ManualCatalog::open_existing(&self.project,&snapshot)?.context("Manual history missing")?.epochs(id,limit)
    }
    pub fn turns(&self,id:&str,after:usize,limit:usize)->Result<Vec<ManualTurnReceipt>>{
        let snapshot=self.project.try_snapshot()?;
        ManualCatalog::open_existing(&self.project,&snapshot)?.context("Manual history missing")?.turns(id,after,limit)
    }
}
/// Native owner displays the exact program/profile/network route and source
/// Task. No launch or durable mutation in the prepare phase.
pub struct TaskManualLaunchReview{
    owner:Uuid,nonce:Uuid,snapshot:StudySnapshot,binding:StudyScheduleBinding,
    head:(u64,String),source:ManualTaskSource,prior:Option<ManualChatHeader>,
    launch:AgentLaunchReview,title:String,
}
impl TaskManualLaunchReview{
    pub fn source(&self)->&ManualTaskSource{&self.source}
    pub fn prior(&self)->Option<&ManualChatHeader>{self.prior.as_ref()}
    pub fn launch(&self)->&AgentLaunchReview{&self.launch}
    pub const fn os_contained(&self)->bool{false}
}
#[derive(Clone,Debug,Eq,PartialEq)]
struct Fence{manual_id:String,revision:u64,epoch:String,phase:SessionPhase,turn:Option<u64>,can_send:bool,can_cancel:bool,can_close:bool}
pub struct ManualSessionView{
    owner:Uuid,nonce:Uuid,fence:Fence,
    pub header:ManualChatHeader,pub epoch:String,pub phase:SessionPhase,pub active_turn:Option<u64>,
    pub preview:String,pub preview_truncated:bool,pub archive_failed:bool,pub worker_reaped:bool,
}
impl ManualSessionView{
    pub fn can_send(&self)->bool{self.fence.can_send}
    pub fn can_cancel(&self)->bool{self.fence.can_cancel}
    pub fn can_close(&self)->bool{self.fence.can_close}
}
pub enum ManualAction{Send(String),Cancel,Close}
#[derive(Debug,PartialEq,Eq)]
pub struct ManualControlReceipt{pub admitted_turn:Option<u64>,pub history_persisted:bool}
struct Actor{
    header:ManualChatHeader,epoch:String,presence:ChatPresence,_profile:ProfileUseLease,
    authority:Arc<Authority>,bytes:usize,pending:Option<u64>,cancelling:bool,preview:String,
    truncated:bool,failed:bool,
}
struct Ended{header:ManualChatHeader,epoch:String,phase:SessionPhase,failed:bool}
pub struct TaskManualRuntime{
    owner:Uuid,project:StudyProject,registry:PathBuf,sessions:SessionManager,
    actor:Option<Actor>,ended:Option<Ended>,review:Option<Uuid>,view:Option<Uuid>,
}
impl TaskManualRuntime{
    pub fn new(project:&StudyProject,guard:ResultGuard)->Result<Self>{
        project.revalidate()?;
        let mut sessions=SessionManager::new();sessions.set_result_guard(guard)?;
        Ok(Self{owner:Uuid::new_v4(),project:project.clone(),registry:default_registry_path()?,sessions,
            actor:None,ended:None,review:None,view:None})
    }
    pub fn prepare(&mut self,task:&str,revision:u64,profile_id:&str,profile_revision:u64)->Result<TaskManualLaunchReview>{
        self.review=None;self.observe()?;
        ensure!(self.actor.is_none(),"Manual ACP actor already open");
        ensure!(default_registry_path()?==self.registry,"Agent settings location changed");
        let snapshot=self.project.try_snapshot()?;
        let binding=StudyScheduleBinding::open(&self.project.root().join("schedule"))?;
        let capture=binding.capture_progress()?;
        let source=verified_source(&self.project,&snapshot,&binding,&capture,task,revision)?;
        let prior=match ManualCatalog::open_existing(&self.project,&snapshot)?{Some(db)=>db.find(&source)?,None=>None};
        if let Some(existing)=&prior{
            ensure!(same_source(&existing.source,&source)&&
                (existing.source.source_epoch.is_none()||existing.source.source_epoch==source.source_epoch),"Existing manual source differs");
            ensure!(self.ended.as_ref().is_none_or(|a|a.header.chat.id!=existing.chat.id||!a.failed),"Previous archive failed; inspect before reconnecting");
        }
        let source=prior.as_ref().map(|h|h.source.clone()).unwrap_or(source);
        let profile=AgentRegistry::load(&self.registry)?.profiles.into_iter()
            .find(|p|p.id==profile_id&&p.revision==profile_revision&&p.enabled).context("Saved Agent profile changed")?;
        let launch=profile.review()?;
        // No task/workspace path is inherited. The provider owns its disposable
        // cwd and inherent capabilities under the displayed trusted-process consent.
        ensure!(launch.cwd().is_none(),"Manual Task session requires a disposable ACP workspace");
        let title=capture.dashboard.schedule.tasks.iter().find(|t|t.id==task).context("Task missing")?.title.clone();
        let title=self.sessions.result_guard().project_prompt(&title)?;
        let nonce=Uuid::new_v4();self.review=Some(nonce);
        Ok(TaskManualLaunchReview{owner:self.owner,nonce,snapshot,binding,head:capture.stamp,source,prior,launch,title})
    }
    pub fn start(&mut self,review:TaskManualLaunchReview,owner_approved:bool,
        auth:impl FnOnce(&[AcpAuthMethod])->Option<String>+Send+'static)->Result<String>{
        let nonce=self.review.take();self.view=None;
        ensure!(owner_approved&&review.owner==self.owner&&nonce==Some(review.nonce),"Exact native launch approval required");
        self.observe()?;ensure!(self.actor.is_none()&&default_registry_path()?==self.registry,"Manual launch changed");
        let authority=Arc::new(Authority{project:self.project.clone(),snapshot:review.snapshot.clone(),binding:review.binding,
            source:review.source.clone(),head:Mutex::new(review.head),live:AtomicBool::new(true)});
        ensure!(authority.current(),"Terminal task changed");
        let profile=review.launch.profile().clone();
        let profile_lease=ProfileUseLease::shared_at(&self.registry,&profile.id)?;
        let current=profile.review()?;
        ensure!(current.program()==review.launch.program()&&current.sha256()==review.launch.sha256()
            &&current.cwd()==review.launch.cwd()&&current.cwd_fingerprint()==review.launch.cwd_fingerprint()
            &&current.auxiliary_hashes()==review.launch.auxiliary_hashes()&&current.network_route()==review.launch.network_route(),"Manual launch review changed");
        let mut db=self.project.try_with_reviewed_snapshot(&review.snapshot,||ManualCatalog::open_write(&self.project,&review.snapshot,true))?;
        ensure!(db.find(&review.source)?==review.prior,"Manual history changed; review again");
        let id=review.prior.as_ref().map(|h|h.chat.id.clone()).unwrap_or_else(||Uuid::new_v4().to_string());
        let presence=db.hold(&id)?;
        let header=self.project.try_with_reviewed_snapshot(&review.snapshot,||{
            ensure!(authority.current(),"Terminal task changed");
            match review.prior{Some(h)=>{ensure!(db.get(&id)?==h,"Manual history changed");Ok(h)}
                None=>db.create(&review.source,&id,&self.project,&review.title)}
        })?;
        let bytes=db.message_bytes(&header)?;
        let live=authority.clone();
        let setup=AcpSessionSetup::new(None,None)?.with_session_authority_guard(move||live.current());
        let choices=profile.config_choices.iter().map(ProfileChoice::acp).collect();
        let launch_receipt=review.launch.clone();
        AgentRegistry::with_reviewed_profiles(&self.registry,&[profile],||{
            ensure!(authority.current(),"Terminal task changed");
            self.sessions.open_new_with_setup(id.clone(),review.launch,choices,setup,true,auth)
        })?;
        let epoch=self.sessions.status(&id).context("Manual ACP actor missing")?.session_epoch;
        let stored=db.begin(&presence,&header,&epoch,&launch_receipt);
        self.ended=None;
        self.actor=Some(Actor{header,epoch:epoch.clone(),presence,_profile:profile_lease,authority,bytes,
            pending:None,cancelling:false,preview:String::new(),truncated:false,failed:stored.is_err()});
        if let Err(error)=stored{
            self.actor.as_ref().unwrap().authority.revoke();let _=self.sessions.close(&id);
            return Err(error.context("Manual launch admitted but epoch archive failed; inspect"));
        }
        Ok(epoch)
    }
    fn observe(&mut self)->Result<()>{
        let result=self.observe_inner();
        if result.is_err(){
            self.review=None;self.view=None;
            if let Some(a)=self.actor.as_mut(){
                a.failed=true;a.authority.revoke();
                let id=a.header.chat.id.clone();
                let _=self.sessions.close(&id);
                if self.sessions.worker_reaped(&id,&a.epoch)&&self.sessions.forget_closed(&id).is_ok(){
                    let a=self.actor.take().expect("observed actor");
                    self.ended=Some(Ended{header:a.header,epoch:a.epoch,phase:SessionPhase::Failed,failed:true});
                }
            }
        }
        result
    }
    fn observe_inner(&mut self)->Result<()>{
        let Some(actor)=self.actor.as_mut()else{return Ok(())};
        let id=actor.header.chat.id.clone();
        if !actor.authority.current(){actor.authority.revoke();let _=self.sessions.close(&id);}
        // The archive remains source-bound after revocation, so an actual
        // admitted turn can finish even if the old task has since been reclaimed.
        let guard=self.sessions.result_guard();
        let update=self.sessions.drain_updates(&id)?;
        for item in update{
            if item.turn==actor.pending&&actor.pending.is_some(){
                if let AcpEvent::AgentText{text}=item.event{
                    if !actor.truncated&&actor.preview.len().saturating_add(text.len())<=64*1024{actor.preview.push_str(&text)}
                    else{actor.truncated=true;}
                }
            }
        }
        if guard.check_bytes(actor.preview.as_bytes()).is_err(){actor.preview.clear();actor.truncated=true;}
        let status=self.sessions.status(&id).context("Manual ACP actor unavailable")?;
        ensure!(status.session_epoch==actor.epoch,"Manual epoch changed");
        if status.transcript_persist_failed||status.telemetry_persist_failed{actor.failed=true;}
        if let Some(turn)=actor.pending{
            if status.completed_turn==Some(turn){
                let actual=self.sessions.last_turn(&id).filter(|t|t.turn==turn).context("Manual terminal result missing")?;
                actor.pending=None;actor.cancelling=false;actor.preview.clear();actor.truncated=false;
                let outcome=match actual.result.stop_reason.as_str(){"end_turn"=>"completed","cancelled"=>"cancelled","cancelled_before_dispatch"=>"cancelled_before_dispatch",_=>"failed"};
                if !actor.failed {
                    let text=actual.result.text;
                    let result=(||->Result<()>{
                        guard.check_bytes(text.as_bytes())?;
                        ensure!(text.len()<=MAX_CHAT_MESSAGE_BYTES,"Manual result exceeds message limit");
                        let mut db=ManualCatalog::open_write(&self.project,&actor.authority.snapshot,false)?;
                        let added=text.len();
                        db.append(&actor.presence,&mut actor.header,&actor.epoch,turn,false,text,outcome)?;
                        actor.bytes+=added;Ok(())
                    })();
                    if result.is_err(){actor.failed=true;}
                }
            }else if matches!(status.phase,SessionPhase::Closed|SessionPhase::Failed){
                actor.pending=None;actor.preview.clear();actor.truncated=false;
            }
        }
        if actor.failed{actor.authority.revoke();let _=self.sessions.close(&id);}
        if actor.pending.is_none()&&self.sessions.worker_reaped(&id,&actor.epoch){
            let state=if actor.failed||status.phase==SessionPhase::Failed{"failed"}else if !actor.authority.current(){"interrupted"}else{"closed"};
            let marked=ManualCatalog::open_write(&self.project,&actor.authority.snapshot,false)
                .and_then(|mut db|db.end(&actor.presence,&actor.epoch,state));
            actor.failed|=marked.is_err();
            self.sessions.forget_closed(&id)?;
            let actor=self.actor.take().unwrap();actor.authority.revoke();
            self.ended=Some(Ended{header:actor.header,epoch:actor.epoch,phase:status.phase,failed:actor.failed});
        }
        Ok(())
    }
    fn projection(&self,nonce:Uuid)->Result<ManualSessionView>{
        let (header,epoch,phase,turn,preview,truncated,failed,reaped,send,cancel,close)=if let Some(a)=&self.actor{
            let status=self.sessions.status(&a.header.chat.id).context("Manual ACP actor unavailable")?;
            let active=a.authority.current();
            let valid=status.session_epoch==a.epoch;ensure!(valid,"Manual epoch changed");
            let safe=self.sessions.result_guard().check_bytes(a.preview.as_bytes()).is_ok();
            (a.header.clone(),a.epoch.clone(),status.phase,a.pending.filter(|t|status.active_turn==Some(*t)),
                if safe{a.preview.clone()}else{String::new()},a.truncated||!safe,a.failed,false,
                active&&!a.failed&&status.phase==SessionPhase::Ready&&a.pending.is_none()&&a.header.chat.message_count+2<=MAX_CHAT_RECORD_MESSAGES,
                status.phase==SessionPhase::Running&&a.pending.is_some()&&!a.cancelling,
                !matches!(status.phase,SessionPhase::Closing|SessionPhase::Closed|SessionPhase::Failed))
        }else{
            let e=self.ended.as_ref().context("No manual ACP session")?;
            (e.header.clone(),e.epoch.clone(),e.phase,None,String::new(),false,e.failed,true,false,false,false)
        };
        let fence=Fence{manual_id:header.chat.id.clone(),revision:header.chat.revision,epoch:epoch.clone(),phase,turn,can_send:send,can_cancel:cancel,can_close:close};
        Ok(ManualSessionView{owner:self.owner,nonce,fence,header,epoch,phase,active_turn:turn,preview,
            preview_truncated:truncated,archive_failed:failed,worker_reaped:reaped})
    }
    pub fn status(&mut self)->Result<ManualSessionView>{
        self.view=None;self.observe()?;let nonce=Uuid::new_v4();let view=self.projection(nonce)?;self.view=Some(nonce);Ok(view)
    }
    pub fn control(&mut self,view:ManualSessionView,action:ManualAction,owner_approved:bool)->Result<ManualControlReceipt>{
        let expected=self.view.take();
        ensure!(owner_approved&&expected==Some(view.nonce)&&view.owner==self.owner,"Exact native owner action required");
        self.observe()?;let now=self.projection(view.nonce)?;
        ensure!(now.fence==view.fence,"Manual Task actor, epoch, turn or revision changed");
        let actor=self.actor.as_mut().context("Manual ACP actor unavailable")?;
        let id=actor.header.chat.id.clone();
        let mut receipt=ManualControlReceipt{admitted_turn:None,history_persisted:!actor.failed};
        match action{
            ManualAction::Send(raw) if now.can_send()=>{
                ensure!(!raw.trim().is_empty()&&raw.len()<=512*1024&&!raw.chars().any(|c|c.is_control()&&!matches!(c,'\n'|'\r'|'\t')),"Invalid manual prompt");
                let guard=self.sessions.result_guard();let text=guard.project_prompt(&raw)?;
                ensure!(!text.trim().is_empty()&&text.len()<=512*1024&&actor.bytes.saturating_add(text.len()).saturating_add(actor.header.chat.title.len())<=MAX_CHAT_RECORD_BYTES,"Manual history capacity reached");
                ensure!(actor.authority.current(),"Terminal task changed");
                let db=ManualCatalog::open_existing(&self.project,&actor.authority.snapshot)?.context("Manual catalog unavailable")?;
                ensure!(db.get(&id)?==actor.header,"Manual history changed");
                drop(db);
                let turn=self.sessions.send(&id,text.clone(),true)?;
                actor.pending=Some(turn);actor.preview.clear();actor.truncated=false;receipt.admitted_turn=Some(turn);
                let result=(||->Result<()>{
                    let mut db=ManualCatalog::open_write(&self.project,&actor.authority.snapshot,false)?;
                    let bytes=text.len();
                    guard.check_bytes(text.as_bytes())?;
                    db.append(&actor.presence,&mut actor.header,&actor.epoch,turn,true,text,"admitted")?;
                    actor.bytes+=bytes;Ok(())
                })();
                if result.is_err(){actor.failed=true;actor.authority.revoke();receipt.history_persisted=false;let _=self.sessions.close(&id);}
            }
            ManualAction::Cancel if now.can_cancel()=>{self.sessions.cancel(&id,now.active_turn.context("No active turn")?)?;actor.cancelling=true;}
            ManualAction::Close if now.can_close()=>{self.sessions.close(&id)?;}
            _=>anyhow::bail!("Manual owner action unavailable"),
        }
        Ok(receipt)
    }
    pub fn shutdown(&mut self)->Result<()>{
        self.review=None;self.view=None;
        let Some(a)=self.actor.as_ref()else{return Ok(())};
        let id=a.header.chat.id.clone();self.sessions.close(&id)?;
        let deadline=Instant::now()+Duration::from_secs(8);
        while self.actor.is_some(){
            if let Err(error)=self.observe(){
                if let Some(a)=self.actor.as_ref(){a.authority.revoke();let _=self.sessions.close(&id);}
                return Err(error);
            }
            if self.actor.is_some(){
                ensure!(Instant::now()<deadline,"Manual ACP worker not yet reaped");
                std::thread::sleep(Duration::from_millis(20));
            }
        }
        ensure!(self.ended.as_ref().is_none_or(|e|!e.failed),"Manual archive failed; inspect local history");
        Ok(())
    }
}
impl Drop for TaskManualRuntime{fn drop(&mut self){if self.shutdown().is_err(){if let Some(a)=&self.actor{a.authority.revoke();}}}}

#[cfg(all(test,unix))]
mod tests{
    use super::*;
    use crate::study_scheduler::{StudyStore,TaskSpec};
    use litshop_plugins::agent_profiles::AgentProfile;
    use std::{fs,path::Path,process::Command};
    fn wait(runtime:&mut TaskManualRuntime,predicate:impl Fn(&ManualSessionView)->bool)->Result<ManualSessionView>{
        let deadline=Instant::now()+Duration::from_secs(15);
        loop{
            let view=runtime.status()?;
            if predicate(&view){return Ok(view)}
            ensure!(!view.archive_failed&&view.phase!=SessionPhase::Failed,"Actual manual ACP failed");
            ensure!(Instant::now()<deadline,"Manual fixture timed out");
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    #[test]
    fn actual_terminal_task_manual_session_then_reopen_without_dag_mutation()->Result<()>{
        let temp=tempfile::tempdir()?;
        let root=temp.path().canonicalize()?.join(format!("litshop-task-manual-{}",Uuid::new_v4()));
        for x in ["config/litshop","home","cache","data","tmp"]{fs::create_dir_all(root.join(x))?;}
        let result=Command::new(std::env::current_exe()?)
            .args(["--exact","task_manual_session::tests::isolated_manual_worker","--ignored","--nocapture"])
            .env_clear().env("PATH","/usr/bin:/bin").env("HOME",root.join("home")).env("XDG_CONFIG_HOME",root.join("config"))
            .env("XDG_CACHE_HOME",root.join("cache")).env("XDG_DATA_HOME",root.join("data")).env("TMPDIR",root.join("tmp"))
            .env("LITSHOP_MANUAL_TEST_ROOT",&root).output()?;
        let stdout=String::from_utf8_lossy(&result.stdout);
        ensure!(result.status.success()&&stdout.contains("test task_manual_session::tests::isolated_manual_worker ... ok"),
            "Manual isolated fixture failed:\n{}\n{}",stdout,String::from_utf8_lossy(&result.stderr));Ok(())
    }
    #[test]
    #[ignore="isolated actual owned ACP fixture"]
    fn isolated_manual_worker()->Result<()>{
        let root=PathBuf::from(std::env::var_os("LITSHOP_MANUAL_TEST_ROOT").context("Isolated test root required")?);
        let suffix=root.file_name().and_then(|n|n.to_str()).and_then(|n|n.strip_prefix("litshop-task-manual-")).context("Invalid isolated root")?;
        ensure!(Uuid::parse_str(suffix)?.get_version_num()==4&&root.canonicalize()?==root&&!root.join("library").exists(),"Refusing nonfresh fixture");
        let library=root.join("library");drop(litshop_core::Library::open(&library)?);
        let project=StudyProject::create(&root.join("studies"),&library,"Manual research","Historical task")?;
        let control=project.root().join("schedule");fs::create_dir(&control)?;
        let mut store=StudyStore::create(&control,"Plan","Goal")?;
        let task=store.add_task(TaskSpec{prompt_config:None,title:"Archived task".into(),prompt:"NEVER_REPLAY_OLD_TASK".into(),dependencies:vec![],parent_id:None})?;
        let pending=store.snapshot()?.tasks.iter().find(|t|t.id==task).unwrap().revision;
        let claim=store.claim_ready(1,&[(task.clone(),pending)].into_iter().collect())?.remove(0);
        store.mark_running(&task,&claim.run_id)?;
        store.finish(&task,&claim.run_id,TaskStatus::Succeeded,"Original result")?;
        let old=store.dashboard()?;
        let revision=old.schedule.tasks.iter().find(|t|t.id==task).unwrap().revision;
        let peer=root.join("peer.py");
        fs::write(&peer,r#"import json,sys
def emit(payload): print(json.dumps(dict(jsonrpc="2.0",**payload)),flush=True)
def reply(r,result): emit(dict(id=r["id"],result=result))
r=json.loads(sys.stdin.readline());assert r["method"]=="initialize";reply(r,{"protocolVersion":1,"agentCapabilities":{}})
r=json.loads(sys.stdin.readline());assert r["method"]=="session/new"
assert "litshop.researchTools" not in r["params"].get("_meta",{})
reply(r,{"sessionId":"manual-fixture"})
for line in sys.stdin:
 r=json.loads(line)
 if r["method"]=="session/prompt":
  text="".join(x.get("text","") for x in r["params"]["prompt"])
  assert "NEVER_REPLAY_OLD_TASK" not in text and "Original result" not in text
  emit(dict(method="session/update",params=dict(sessionId="manual-fixture",update=dict(sessionUpdate="agent_message_chunk",content=dict(type="text",text="actual response "+text)))))
  reply(r,{"stopReason":"end_turn"})
 elif r["method"]=="session/cancel": pass
 else: raise ValueError(r["method"])
"#)?;
        let mut profile=AgentProfile::new("Manual fixture".into(),Path::new("/usr/bin/python3").canonicalize()?)?;
        profile.args=vec![peer.to_str().unwrap().into()];profile.timeout_seconds=10;
        let registry=default_registry_path()?;let mut profiles=AgentRegistry::load(&registry)?;
        profiles.insert(profile.clone())?;profiles.save(&registry)?;
        let history=TaskManualHistory::open(&project)?;
        let mut runtime=TaskManualRuntime::new(&project,ResultGuard::default())?;
        assert!(runtime.prepare(&task,pending,&profile.id,profile.revision).is_err());
        let denied=runtime.prepare(&task,revision,&profile.id,profile.revision)?;
        assert_eq!(denied.source().attempt_id.as_deref(),Some(claim.run_id.as_str()));
        assert!(runtime.start(denied,false,|_|None).is_err());
        assert!(history.list(&task,0,10)?.is_empty());assert!(!project.root().join("task-manual-chats.sqlite3").exists());
        let review=runtime.prepare(&task,revision,&profile.id,profile.revision)?;
        let epoch=runtime.start(review,true,|_|None)?;
        let ready=wait(&mut runtime,|v|v.can_send())?;
        let newer=runtime.status()?;
        assert!(runtime.control(ready,ManualAction::Send("stale".into()),true).is_err());
        assert!(runtime.control(newer,ManualAction::Send("consumed".into()),true).is_err());
        let ready=runtime.status()?;
        let receipt=runtime.control(ready,ManualAction::Send("真实手工对话".into()),true)?;
        assert!(receipt.history_persisted&&receipt.admitted_turn.is_some());
        let complete=wait(&mut runtime,|v|v.can_send()&&v.header.chat.message_count==2)?;
        let id=complete.header.chat.id.clone();assert!(complete.preview.is_empty());
        let page=history.page(&id,complete.header.chat.revision,ChatMessageCursor::default(),8)?.unwrap();
        assert_eq!(page.chunks[0].text,"真实手工对话");assert!(page.chunks[1].text.contains("actual response"));
        let turns=history.turns(&id,0,8)?;assert_eq!(turns[0].epoch,epoch);assert_eq!(turns[0].outcome,"completed");
        runtime.control(complete,ManualAction::Close,true)?;
        let closed=wait(&mut runtime,|v|v.worker_reaped)?;
        assert_eq!(store.dashboard()?,old);
        let review=runtime.prepare(&task,revision,&profile.id,profile.revision)?;
        assert_eq!(review.prior().unwrap().chat.id,id);
        let fresh=runtime.start(review,true,|_|None)?;assert_ne!(fresh,epoch);
        let ready=wait(&mut runtime,|v|v.can_send())?;
        assert_eq!(ready.header.chat.message_count,closed.header.chat.message_count);
        let receipt=runtime.control(ready,ManualAction::Send("second epoch".into()),true)?;
        assert!(receipt.history_persisted);
        let complete=wait(&mut runtime,|v|v.can_send()&&v.header.chat.message_count==4)?;
        assert_eq!(history.epochs(&id,8)?.len(),2);
        assert_eq!(store.dashboard()?,old);
        // Existing scheduler explicitly invalidates the task, independently of
        // this manual actor. Old manual history remains visible; no new send.
        store.invalidate(&task,revision,"Owner invalidation")?;
        assert!(runtime.control(complete,ManualAction::Send("no stale task".into()),true).is_err());
        wait(&mut runtime,|v|v.worker_reaped)?;
        assert_eq!(history.list(&task,0,10)?[0].chat.message_count,4);
        assert_eq!(store.snapshot()?.tasks[0].status,TaskStatus::Invalidated);
        Ok(())
    }
}
