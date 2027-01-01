//! Owner-manual continuation of a terminal Task, not a scheduler attempt.
//! A fresh, explicitly reviewed trusted-process ACP actor gets no old
//! transcript, workspace/literature tools, project task scope or secrets.
//! The old task/attempt remains immutable and is displayed with this extension.
//! Native owner port only; do not expose launch authority to browser/Agent.
use anyhow::{ensure,Context,Result};
use crate::{
    agent_chat_catalog::{ChatMessageCursor,ChatMessagePage,ChatPresence,ManualCatalog,ManualActivityLease,hold_manual_activity,
        ManualChatHeader,ManualEpochReceipt,ManualTaskSource,ManualTurnReceipt,
        MAX_CHAT_RECORD_BYTES,MAX_CHAT_RECORD_MESSAGES,MAX_CHAT_MESSAGE_BYTES},
    study_project::{StudyProject,StudySnapshot},
    study_scheduler::{StudyScheduleBinding,ProgressCapture,TaskStatus,StudyStore,MainCoordinatorSession,CoordinatorPhase,HandoffEndpoint,ReclaimRequest,ReclaimRecord,ReclaimState},
};
use litshop_plugins::{
    acp::{AcpAuthMethod,AcpEvent,AcpSessionSetup,AcpConnectFailure},acp_sessions::{SessionBinding,SessionManager,SessionPhase,SessionStatus},
    agent_profiles::{AgentLaunchReview,AgentProfile,AgentRegistry,ProfileChoice,ProfileUseLease,default_registry_path},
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
    /// Lookup only the current exact terminal task incarnation; old manual
    /// records remain independently readable through the paginated list.
    pub fn current(&self,task_id:&str,task_revision:u64)->Result<Option<ManualChatHeader>>{
        let snapshot=self.project.try_snapshot()?;
        let result=match ManualCatalog::open_existing(&self.project,&snapshot)?{
            Some(db)=>db.current(snapshot.generation,task_id,task_revision)?,
            None=>None,
        };
        ensure!(self.project.try_snapshot()?==snapshot,"Manual history project changed");
        Ok(result)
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
/// Cancellation and the visible turn must describe the same observed
/// physical ACP turn. A worker can clear its active turn before the manual
/// archive persists the result and the runtime finally returns Ready.
fn projected_manual_turn(pending:Option<u64>,active:Option<u64>,phase:SessionPhase,closing:bool,cancelling:bool,worker_reaped:bool)->(Option<u64>,bool){
    let turn=pending.filter(|t|active==Some(*t)&&!worker_reaped);
    let cancel=!closing&&!cancelling&&phase==SessionPhase::Running&&turn.is_some();
    (turn,cancel)
}
#[derive(Clone,Debug,Eq,PartialEq)]
struct Fence{manual_id:String,revision:u64,epoch:String,phase:SessionPhase,turn:Option<u64>,can_send:bool,can_cancel:bool,can_close:bool}
pub struct ManualSessionView{
    owner:Uuid,nonce:Uuid,fence:Fence,
    pub header:ManualChatHeader,pub epoch:String,pub phase:SessionPhase,pub active_turn:Option<u64>,
    pub preview:String,pub preview_truncated:bool,pub archive_failed:bool,pub worker_reaped:bool,
    pub connection_failure:Option<AcpConnectFailure>,
    /// Host-only same read-only display shape as the Coordinator, but
    /// generated from this manual actor's own private SessionManager.
    pub telemetry:Option<crate::native_research_owner::NativeMainTelemetry>,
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
    header:ManualChatHeader,epoch:String,presence:ChatPresence,_activity:ManualActivityLease,_profile:ProfileUseLease,
    // Exact original approved launch binding, held only for current
    // runtime observation. Neither field is a new grant or display value.
    telemetry_profile:AgentProfile,telemetry_binding:SessionBinding,
    authority:Arc<Authority>,bytes:usize,pending:Option<u64>,cancelling:bool,preview:String,
    truncated:bool,failed:bool,
}
struct Ended{header:ManualChatHeader,epoch:String,phase:SessionPhase,failed:bool,connection_failure:Option<AcpConnectFailure>}
struct ReclaimPermit{request:ReclaimRequest,attempted_delivery:bool}
#[derive(Clone,Debug,PartialEq,Eq)]
pub enum ManualReclaimUpdate{
    /// Actual transport admission, not provider decision or new dispatch.
    Sent{request_id:String,turn:u64},
    Resolved(ReclaimRecord),
}
pub struct TaskManualRuntime{
    owner:Uuid,project:StudyProject,registry:PathBuf,sessions:SessionManager,
    actor:Option<Actor>,orphan_activity:Option<ManualActivityLease>,ended:Option<Ended>,review:Option<Uuid>,view:Option<Uuid>,reclaim:Option<ReclaimPermit>,closing:bool,
}
impl TaskManualRuntime{
    pub fn new(project:&StudyProject,guard:ResultGuard)->Result<Self>{
        project.revalidate()?;
        let mut sessions=SessionManager::new();sessions.set_result_guard(guard)?;
        Ok(Self{owner:Uuid::new_v4(),project:project.clone(),registry:default_registry_path()?,sessions,
            actor:None,orphan_activity:None,ended:None,review:None,view:None,reclaim:None,closing:false})
    }
    pub(crate) fn reclaim_task_id(&self)->Option<&str>{self.actor.as_ref().map(|a|a.header.source.task_id.as_str())}
    pub(crate) fn reclaim_available(&self)->bool{self.reclaim.is_none()&&self.actor.as_ref().is_some_and(|a|a.header.source.attempt_id.is_some()&&matches!(a.header.source.status,TaskStatus::Succeeded|TaskStatus::Failed|TaskStatus::Cancelled|TaskStatus::Interrupted)&&!a.failed&&a.pending.is_none())}
    pub fn prepare(&mut self,task:&str,revision:u64,profile_id:&str,profile_revision:u64)->Result<TaskManualLaunchReview>{
        self.review=None;self.observe()?;
        ensure!(!self.live(),"Manual ACP actor already open or not reaped");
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
        self.observe()?;ensure!(!self.live()&&default_registry_path()?==self.registry,"Manual launch changed or prior worker not reaped");
        let authority=Arc::new(Authority{project:self.project.clone(),snapshot:review.snapshot.clone(),binding:review.binding,
            source:review.source.clone(),head:Mutex::new(review.head),live:AtomicBool::new(true)});
        ensure!(authority.current(),"Terminal task changed");
        let profile=review.launch.profile().clone();
        let profile_lease=ProfileUseLease::shared_at(&self.registry,&profile.id)?;
        let current=profile.review()?;
        ensure!(current.program()==review.launch.program()&&current.sha256()==review.launch.sha256()
            &&current.cwd()==review.launch.cwd()&&current.cwd_fingerprint()==review.launch.cwd_fingerprint()
            &&current.auxiliary_hashes()==review.launch.auxiliary_hashes()&&current.network_route()==review.launch.network_route(),"Manual launch review changed");
        // Hold until the actual worker is joined, including archive
        // failure/recovery. No new manual actor during portable capture.
        let activity=hold_manual_activity(&self.project)?;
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
        let admission=AgentRegistry::with_reviewed_profiles(&self.registry,&[profile],||{
            ensure!(authority.current(),"Terminal task changed");
            self.sessions.open_new_with_setup(id.clone(),review.launch,choices,setup,true,auth)
        });
        if let Err(e)=admission{
            if self.sessions.owned_worker_count()!=0{self.orphan_activity=Some(activity);self.sessions.request_owned_workers_close();}
            return Err(e)
        }
        let epoch=match self.sessions.status(&id){Some(s)=>s.session_epoch,None=>{
            if self.sessions.owned_worker_count()!=0{self.orphan_activity=Some(activity);self.sessions.request_owned_workers_close();}
            anyhow::bail!("Manual ACP actor missing")
        }};
        let stored=db.begin(&presence,&header,&epoch,&launch_receipt);
        self.ended=None;self.closing=false;
        let telemetry_binding=SessionBinding{profile_id:launch_receipt.profile().id.clone(),profile_revision:launch_receipt.profile().revision,
            executable_sha256:launch_receipt.sha256().into(),auxiliary_fingerprint:launch_receipt.auxiliary_fingerprint(),
            cwd_fingerprint:launch_receipt.cwd_fingerprint().map(str::to_owned),managed:None};
        self.actor=Some(Actor{header,epoch:epoch.clone(),presence,_activity:activity,_profile:profile_lease,
            telemetry_profile:launch_receipt.profile().clone(),telemetry_binding,authority,bytes,
            pending:None,cancelling:false,preview:String::new(),truncated:false,failed:stored.is_err()});
        if let Err(error)=stored{
            self.actor.as_ref().unwrap().authority.revoke();let _=self.sessions.request_owned_worker_close(&id);
            return Err(error.context("Manual launch admitted but epoch archive failed; inspect"));
        }
        Ok(epoch)
    }
    fn observe(&mut self)->Result<()>{
        let result=self.observe_inner();
        if result.is_err(){
            self.review=None;self.view=None;self.reclaim=None;
            if let Some(a)=self.actor.as_mut(){
                a.failed=true;a.authority.revoke();
                let id=a.header.chat.id.clone();
                let _=self.sessions.request_owned_worker_close(&id);
                let failure=self.sessions.try_observed_status(&id).and_then(|s|s.connection_failure);
                if self.sessions.worker_reaped(&id,&a.epoch)&&self.sessions.forget_closed(&id).is_ok(){
                    let a=self.actor.take().expect("observed actor");
                    self.ended=Some(Ended{header:a.header,epoch:a.epoch,phase:SessionPhase::Failed,failed:true,connection_failure:failure});
                }
            }
        }
        result
    }
    fn observe_inner(&mut self)->Result<()>{
        let Some(actor)=self.actor.as_mut()else{return Ok(())};
        let id=actor.header.chat.id.clone();
        if !actor.authority.current(){actor.authority.revoke();let _=self.sessions.request_owned_worker_close(&id);}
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
        if actor.failed{actor.authority.revoke();let _=self.sessions.request_owned_worker_close(&id);}
        if actor.pending.is_none()&&self.sessions.worker_reaped(&id,&actor.epoch){
            let state=if actor.failed||status.phase==SessionPhase::Failed{"failed"}else if !actor.authority.current(){"interrupted"}else{"closed"};
            let marked=ManualCatalog::open_write(&self.project,&actor.authority.snapshot,false)
                .and_then(|mut db|db.end(&actor.presence,&actor.epoch,state));
            actor.failed|=marked.is_err();
            self.sessions.forget_closed(&id)?;
            let actor=self.actor.take().unwrap();actor.authority.revoke();self.reclaim=None;
            self.ended=Some(Ended{header:actor.header,epoch:actor.epoch,phase:status.phase,failed:actor.failed,connection_failure:status.connection_failure});
        }
        Ok(())
    }
    /// Reuse only the typed display reducer, never the Coordinator's or
    /// ordinary conversation's actor, state, workspace or control token.
    fn composer_telemetry(&self,a:&Actor,status:&SessionStatus,active:bool)->Option<crate::native_research_owner::NativeMainTelemetry>{
        let id=&a.header.chat.id;
        let current_profile=||default_registry_path().ok().as_ref()==Some(&self.registry)
            &&AgentRegistry::load(&self.registry).is_ok_and(|registry|registry.profiles.iter().any(|p|p==&a.telemetry_profile));
        if !active||self.closing||a.failed||a.header.chat.readonly||a.presence.id()!=id.as_str()
            ||a.header.source!=a.authority.source
            ||a.header.chat.project.as_ref().is_none_or(|p|p.id!=a.authority.snapshot.id||p.generation!=a.authority.snapshot.generation
                ||p.root.as_path()!=self.project.root())
            ||status.local_id!=*id||status.session_epoch!=a.epoch||status.binding!=a.telemetry_binding
            ||status.remote_id.as_ref().is_none_or(String::is_empty)||!matches!(status.phase,SessionPhase::Ready|SessionPhase::Running)
            ||!self.sessions.owned_worker_present(id)||self.sessions.owned_worker_returned(id)||!current_profile(){return None;}
        let same=|actual:&SessionStatus|actual.local_id==status.local_id&&actual.session_epoch==status.session_epoch
            &&actual.config_revision==status.config_revision&&actual.runtime_revision==status.runtime_revision
            &&actual.phase==status.phase&&actual.binding==status.binding&&actual.remote_id==status.remote_id;
        if !same(&self.sessions.try_observed_status(id)?){return None;}
        let view=crate::native_research_owner::NativeMainTelemetry::from_status(&a.telemetry_profile,status,&self.sessions.result_guard())?;
        (a.authority.current()&&current_profile()&&same(&self.sessions.try_observed_status(id)?)
            &&!self.sessions.owned_worker_returned(id)).then_some(view)
    }
    fn projection(&self,nonce:Uuid)->Result<ManualSessionView>{
        let (header,epoch,phase,turn,preview,truncated,failed,reaped,send,cancel,close,connection_failure,telemetry)=if let Some(a)=&self.actor{
            let status=self.sessions.status(&a.header.chat.id).context("Manual ACP actor unavailable")?;
            let active=a.authority.current();
            let valid=status.session_epoch==a.epoch;ensure!(valid,"Manual epoch changed");
            let safe=self.sessions.result_guard().check_bytes(a.preview.as_bytes()).is_ok();
            let (turn,cancel)=projected_manual_turn(a.pending,status.active_turn,status.phase,self.closing,a.cancelling,self.sessions.worker_reaped(&a.header.chat.id,&a.epoch));
            (a.header.clone(),a.epoch.clone(),status.phase,turn,
                if safe{a.preview.clone()}else{String::new()},a.truncated||!safe,a.failed,false,
                active&&!self.closing&&!a.failed&&status.phase==SessionPhase::Ready&&a.pending.is_none()&&a.header.chat.message_count+2<=MAX_CHAT_RECORD_MESSAGES,
                cancel,
                !self.closing&&!matches!(status.phase,SessionPhase::Closing|SessionPhase::Closed|SessionPhase::Failed),status.connection_failure,
                self.composer_telemetry(a,&status,active))
        }else{
            let e=self.ended.as_ref().context("No manual ACP session")?;
            (e.header.clone(),e.epoch.clone(),e.phase,None,String::new(),false,e.failed,true,false,false,false,e.connection_failure,None)
        };
        let fence=Fence{manual_id:header.chat.id.clone(),revision:header.chat.revision,epoch:epoch.clone(),phase,turn,can_send:send,can_cancel:cancel,can_close:close};
        Ok(ManualSessionView{owner:self.owner,nonce,fence,header,epoch,phase,active_turn:turn,preview,
            preview_truncated:truncated,archive_failed:failed,worker_reaped:reaped,connection_failure,telemetry})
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
                if result.is_err(){actor.failed=true;actor.authority.revoke();receipt.history_persisted=false;let _=self.sessions.request_owned_worker_close(&id);}
            }
            ManualAction::Cancel if now.can_cancel()=>{self.sessions.cancel(&id,now.active_turn.context("No active turn")?)?;actor.cancelling=true;}
            ManualAction::Close if now.can_close()=>{self.reclaim=None;self.closing=true;self.sessions.request_owned_workers_close();}
            _=>anyhow::bail!("Manual owner action unavailable"),
        }
        Ok(receipt)
    }
    /// Native owner can request the running Coordinator to decide whether
    /// this exact terminal task should be made eligible for a new attempt.
    /// No model-supplied fake manual epoch and no direct task reactivation.
    /// The request remains a journal item for delivery to the Coordinator.
    pub fn request_reclaim(&mut self,view:ManualSessionView,store:&mut StudyStore,
        coordinator:&MainCoordinatorSession,coordinator_sessions:&SessionManager,reason:String,owner_approved:bool)->Result<ReclaimRecord>{
        let nonce=self.view.take();
        ensure!(owner_approved&&view.owner==self.owner&&nonce==Some(view.nonce)&&self.reclaim.is_none(),"Exact native owner reclaim action required or request already pending");
        self.observe()?;
        ensure!(self.projection(view.nonce)?.fence==view.fence&&view.can_send(),"Manual actor changed or not idle");
        let manual=self.actor.as_ref().context("Manual ACP actor unavailable")?;
        let actor=coordinator.live_reclaim_actor(coordinator_sessions)?;
        let snapshot=&manual.authority.snapshot;
        let m=store.coordinator_progress()?.context("Current Coordinator missing")?;
        ensure!(m.actor.as_ref()==Some(&actor)&&m.phase==CoordinatorPhase::RecordedActive
            &&actor.project_id==snapshot.id&&actor.project_generation==snapshot.generation,"Coordinator authority changed");
        let source=&manual.header.source;
        ensure!(matches!(source.status,TaskStatus::Succeeded|TaskStatus::Failed|TaskStatus::Cancelled|TaskStatus::Interrupted),
            "Invalidated task cannot be reclaimed");
        let request=ReclaimRequest{request_id:Uuid::new_v4().to_string(),task_id:source.task_id.clone(),terminal_revision:source.task_revision,
            terminal_attempt_id:source.attempt_id.clone().context("No actual terminal attempt to reclaim")?,
            manual_session_epoch:manual.epoch.clone(),coordinator:HandoffEndpoint::Coordinator{conversation_id:actor.conversation_id.clone(),
                revision:m.revision,session_epoch:actor.session_epoch.clone()},reason};
        // Do not probe scheduler via a second reader inside its own write
        // transaction. Its projection checks the exact terminal revision.
        let live=||self.reclaim_live(manual,&actor,coordinator,coordinator_sessions);
        let record=store.request_task_reclaim(&self.project,snapshot,request.clone(),&self.sessions.result_guard(),&live)?;
        // The user's explicit request authorizes a one-time prompt to this
        // exact actual Coordinator and consumption if approved. Never inherit
        // this in-memory permission on restart or silently resend on failure.
        self.reclaim=Some(ReclaimPermit{request,attempted_delivery:false});
        Ok(record)
    }
    fn reclaim_live(&self,manual:&Actor,actor:&crate::study_scheduler::CoordinatorActor,
        coordinator:&MainCoordinatorSession,coordinator_sessions:&SessionManager)->bool{
        manual.authority.live.load(Ordering::Acquire)&&!manual.failed&&manual.pending.is_none()
            &&self.sessions.status(&manual.header.chat.id).is_some_and(|s|s.session_epoch==manual.epoch&&s.phase==SessionPhase::Ready)
            &&coordinator.live_reclaim_actor(coordinator_sessions).is_ok_and(|a|a==*actor)
            &&ManualCatalog::open_existing(&self.project,&manual.authority.snapshot).ok().flatten().is_some_and(|db|
                db.get(&manual.header.chat.id).is_ok_and(|h|h==manual.header)
                &&db.is_open_epoch(&manual.header.chat.id,&manual.epoch).unwrap_or(false))
    }
    /// Owner host tick: send the explicitly requested review once to
    /// the actual selected Coordinator when logically idle. Its decision tool
    /// writes the exact receipt. Consume that decision without a second
    /// owner modal; the initial request only allowed fresh *pending* work.
    /// No replay on restart, transport uncertainty or scope change.
    pub fn poll_reclaim(&mut self,store:&mut StudyStore,coordinator:&MainCoordinatorSession,
        coordinator_sessions:&SessionManager)->Result<Option<ManualReclaimUpdate>>{
        self.observe()?;
        let Some(mut permit)=self.reclaim.take()else{return Ok(None)};
        let manual=self.actor.as_ref().context("Manual reclaim actor unavailable")?;
        let actor=coordinator.live_reclaim_actor(coordinator_sessions)?;
        ensure!(matches!(&permit.request.coordinator,HandoffEndpoint::Coordinator{conversation_id,session_epoch,..}
            if conversation_id==&actor.conversation_id&&session_epoch==&actor.session_epoch),"Coordinator epoch changed; request revoked");
        ensure!(permit.request.manual_session_epoch==manual.epoch&&manual.authority.current(),"Manual source no longer current");
        let record=store.exact_reclaim(&self.project,&manual.authority.snapshot,&permit.request.request_id)?;
        ensure!(record.request==permit.request&&record.superseded_by.is_none(),"Reclaim request changed or superseded");
        match &record.state{
            ReclaimState::Requested=>{
                if !permit.attempted_delivery&&manual.pending.is_none()&&!manual.failed
                    &&self.sessions.status(&manual.header.chat.id).is_some_and(|s|s.phase==SessionPhase::Ready&&s.session_epoch==manual.epoch)
                    &&coordinator.fresh_turn_ready(coordinator_sessions,true){
                    // The task message, title and reason are read from the
                    // scoped list tool. Send only the host-generated request
                    // ID; no arbitrary user data or secret in the reminder.
                    permit.attempted_delivery=true;
                    let text=format!("Terminal task reclaim request {}. Call list_task_reclaims to inspect this request, then decide_task_reclaim. Approval does not launch a new attempt.",record.request.request_id);
                    let turn=coordinator.send_reclaim_notification(store,coordinator_sessions,text)?;
                    self.reclaim=Some(permit);
                    return Ok(Some(ManualReclaimUpdate::Sent{request_id:record.request.request_id,turn}));
                }
                self.reclaim=Some(permit);Ok(None)
            }
            ReclaimState::Rejected{..}=>Ok(Some(ManualReclaimUpdate::Resolved(record))),
            ReclaimState::Approved{..}=>{
                // A manual owner may still converse while the review is
                // pending; wait for its admitted turn to settle before
                // retiring it. The original approval's expiry still applies.
                if manual.pending.is_some()||!self.sessions.status(&manual.header.chat.id).is_some_and(|s|s.phase==SessionPhase::Ready){
                    self.reclaim=Some(permit);return Ok(None)
                }
                let live=||self.reclaim_live(manual,&actor,coordinator,coordinator_sessions);
                let result=store.consume_reviewed_task_reclaim(&self.project,&manual.authority.snapshot,&record,
                    &manual.header.source,&manual.epoch,&actor,&self.sessions.result_guard(),&live);
                // Success or an uncertain commit cannot leave the retired old
                // manual actor able to issue further API prompts.
                if result.is_ok()||store.snapshot().is_err(){
                    manual.authority.revoke();let _=self.sessions.request_owned_worker_close(&manual.header.chat.id);
                }
                result.map(|r|Some(ManualReclaimUpdate::Resolved(r)))
            }
            ReclaimState::Consumed{..}=>anyhow::bail!("Reclaim already consumed; inspect the scheduler"),
        }
    }
    pub(crate) fn tick(&mut self)->Result<()> {
        if self.actor.is_none()&&self.sessions.owned_worker_count()!=0{
            self.force_reap_tick();anyhow::bail!("Untracked manual worker closing; inspect launch receipt");
        }
        self.observe()
    }
    pub(crate) fn live(&self)->bool { self.actor.is_some()||self.sessions.owned_worker_count()!=0 }
    pub(crate) fn request_close(&mut self)->Result<()>{
        self.review=None;self.view=None;self.reclaim=None;self.closing=true;
        // Even a failed synchronous launch may have an owned worker without
        // an exposed actor receipt. Always cancel all actually owned entries.
        self.sessions.request_owned_workers_close();Ok(())
    }
    /// Journal unavailable or normal teardown failed. Only cancel and join
    /// actual workers. Keep the project/manual presence until returned; no
    /// synthetic complete/closed archive receipt. The next explicit open can
    /// recover abandoned recorded epochs as Interrupted.
    pub(crate) fn force_reap_tick(&mut self)->bool{
        self.review=None;self.view=None;self.reclaim=None;self.closing=true;
        let failure=self.actor.as_ref().and_then(|a|self.sessions.try_observed_status(&a.header.chat.id)).and_then(|s|s.connection_failure);
        if let Some(a)=self.actor.as_mut(){a.failed=true;a.authority.revoke();}
        self.sessions.request_owned_workers_close();
        let mut changed=self.sessions.reap_returned_owned_workers()>0;
        if self.sessions.owned_worker_count()==0{
            self.orphan_activity.take();
            if let Some(a)=self.actor.take(){
                self.ended=Some(Ended{header:a.header,epoch:a.epoch,phase:SessionPhase::Failed,failed:true,connection_failure:failure});
                changed=true;
            }
        }
        changed
    }
    pub fn shutdown(&mut self)->Result<()>{
        self.request_close()?;
        let deadline=Instant::now()+Duration::from_secs(8);
        let mut failed=false;
        while self.live(){
            if failed||Instant::now()>=deadline{
                failed=true;self.force_reap_tick();
            }else if self.observe().is_err(){failed=true;}
            if self.live(){std::thread::sleep(Duration::from_millis(20));}
        }
        ensure!(!failed&&self.ended.as_ref().is_none_or(|e|!e.failed),"Manual worker reaped; archive outcome needs inspection");
        Ok(())
    }
}
impl Drop for TaskManualRuntime{fn drop(&mut self){let _=self.shutdown();}}

#[cfg(all(test,unix))]
mod tests{
    #[test]
    fn manual_cancel_projection_requires_exact_live_physical_turn(){
        use super::{projected_manual_turn,SessionPhase};
        use SessionPhase::{Running,Ready};
        assert_eq!(projected_manual_turn(Some(7),None,Running,false,false,false),(None,false),"Provider turn cleared while archive pending");
        assert_eq!(projected_manual_turn(Some(7),Some(8),Running,false,false,false),(None,false),"Mismatched physical turn");
        assert_eq!(projected_manual_turn(Some(7),Some(7),Running,false,false,false),(Some(7),true));
        assert_eq!(projected_manual_turn(Some(7),Some(7),Running,true,false,false),(Some(7),false));
        assert_eq!(projected_manual_turn(Some(7),Some(7),Running,false,true,false),(Some(7),false));
        assert_eq!(projected_manual_turn(Some(7),Some(7),Running,false,false,true),(None,false),"Already reaped worker");
        assert_eq!(projected_manual_turn(Some(7),Some(7),Ready,false,false,false),(Some(7),false));
        assert_eq!(projected_manual_turn(None,Some(7),Running,false,false,false),(None,false));
    }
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
    fn exact_manual_history_lookup_does_not_scan_first_sixteen_old_rows()->Result<()>{
        let temp=tempfile::tempdir()?;let root=temp.path().canonicalize()?;
        let library=root.join("library");drop(litshop_core::Library::open(&library)?);
        let project=StudyProject::create(&root.join("studies"),&library,"Manual research","Exact history")?;
        let snapshot=project.snapshot()?;let task=Uuid::new_v4().to_string();
        let mut db=ManualCatalog::open_write(&project,&snapshot,true)?;
        let mut expected=None;
        for rev in 1..=20{
            let source=ManualTaskSource{project_id:snapshot.id.clone(),project_generation:snapshot.generation,task_id:task.clone(),task_revision:rev,status:TaskStatus::Cancelled,attempt_id:None,attempt_claim_revision:None,source_epoch:None};
            let header=db.create(&source,&Uuid::new_v4().to_string(),&project,"Manual fixture")?;
            if rev==20{expected=Some(header);}
        }
        assert!(db.list(&task,0,16)?.iter().all(|r|r.source.task_revision<20));
        assert!(db.current(snapshot.generation+1,&task,20)?.is_none());drop(db);
        let history=TaskManualHistory::open(&project)?;
        assert_eq!(history.current(&task,20)?,expected);
        assert!(history.current(&task,21)?.is_none());
        let header=expected.unwrap();
        let page=history.page(&header.chat.id,header.chat.revision,ChatMessageCursor::default(),8)?.unwrap();
        assert!(page.chunks.is_empty()&&page.next.is_none());
        Ok(())
    }
    #[test]
    fn actual_xml_reclaim_waits_for_logical_idle_and_consumes_exact_decision_once()->Result<()>{
        let temp=tempfile::tempdir()?;
        let root=temp.path().canonicalize()?.join(format!("litshop-xml-reclaim-{}",Uuid::new_v4()));
        for x in ["config/litshop","home","cache","data","tmp"]{fs::create_dir_all(root.join(x))?;}
        let result=Command::new(std::env::current_exe()?)
            .args(["--exact","task_manual_session::tests::isolated_xml_reclaim_worker","--ignored","--nocapture"])
            .env_clear().env("PATH","/usr/bin:/bin").env("HOME",root.join("home")).env("XDG_CONFIG_HOME",root.join("config"))
            .env("XDG_CACHE_HOME",root.join("cache")).env("XDG_DATA_HOME",root.join("data")).env("TMPDIR",root.join("tmp"))
            .env("LITSHOP_XML_RECLAIM_TEST_ROOT",&root).output()?;
        let stdout=String::from_utf8_lossy(&result.stdout);
        ensure!(result.status.success()&&stdout.contains("test task_manual_session::tests::isolated_xml_reclaim_worker ... ok"),
            "Actual XML reclaim isolated fixture failed:\n{}\n{}",stdout,String::from_utf8_lossy(&result.stderr));Ok(())
    }
    #[test]
    #[ignore="isolated actual owned XML ACP reclaim fixture"]
    fn isolated_xml_reclaim_worker()->Result<()>{
        use crate::{study_project::StudyAgentRole,study_scheduler::{MainSessionReview,MainWorkflowSelection,TaskSpec}};
        use litshop_plugins::{agent_profiles::{ResearchAccess,ResearchTransport},agent_loop::TerminalReason};
        let root=PathBuf::from(std::env::var_os("LITSHOP_XML_RECLAIM_TEST_ROOT").context("Isolated fixture root required")?);
        let suffix=root.file_name().and_then(|n|n.to_str()).and_then(|n|n.strip_prefix("litshop-xml-reclaim-")).context("Invalid fixture root")?;
        ensure!(Uuid::parse_str(suffix)?.get_version_num()==4&&root.canonicalize()?==root&&!root.join("library").exists(),"Refusing nonfresh fixture");
        let library=root.join("library");drop(litshop_core::Library::open(&library)?);
        let project=StudyProject::create(&root.join("studies"),&library,"XML reclaim fixture","")?;
        let control=project.root().join("schedule");fs::create_dir(&control)?;
        let mut store=StudyStore::create(&control,"XML reclaim fixture","")?;
        let task=store.add_task(TaskSpec{prompt_config:None,title:"Terminal task".into(),prompt:"Prior work".into(),dependencies:vec![],parent_id:None})?;
        let old=store.snapshot()?.tasks[0].revision;
        let claim=store.claim_ready(1,&[(task.clone(),old)].into_iter().collect())?.remove(0);
        store.mark_running(&task,&claim.run_id)?;store.finish(&task,&claim.run_id,TaskStatus::Succeeded,"Old historical output")?;
        let revision=store.snapshot()?.tasks[0].revision;
        let peer=root.join("peer.py");fs::write(&peer,include_str!("../tests/fixtures/owned_xml_reclaim_coordinator.py"))?;
        let mut profile=AgentProfile::new("XML reclaim controlled peer".into(),Path::new("/usr/bin/python3").canonicalize()?)?;
        profile.args=vec![peer.to_str().context("Fixture path")?.into()];profile.timeout_seconds=15;
        profile.research_access=ResearchAccess::ReadWrite;profile.research_transport=ResearchTransport::Xml;
        profile.research_tools=Some(std::collections::BTreeSet::from([litshop_plugins::todo_wire::DELEGATE.into()]));
        let registry=default_registry_path()?;let mut profiles=AgentRegistry::load(&registry)?;
        profiles.insert(profile.clone())?;profiles.save(&registry)?;
        let snapshot=project.declare_agent(project.snapshot()?.generation,StudyAgentRole::Coordinator,"Coordinator",&profile.id,&profile.name)?;
        let binding=snapshot.agent_bindings.iter().find(|b|b.role==StudyAgentRole::Coordinator).unwrap();
        let review=MainSessionReview::prepare(&store,&project,&snapshot,&registry,&binding.id,MainWorkflowSelection{metadata:true,checklist:false,delegate:true,result_proposal:false})?;
        assert!(review.uses_xml());
        let guard=ResultGuard::default();let mut sessions=SessionManager::new();sessions.set_result_guard(guard.clone())?;
        let mut coordinator=MainCoordinatorSession::start(&mut store,&mut sessions,review,true)?;
        let deadline=Instant::now()+Duration::from_secs(15);
        while coordinator.live_reclaim_actor(&sessions).is_err(){
            coordinator.poll(&mut store,&mut sessions)?;
            ensure!(Instant::now()<deadline,"Actual XML Coordinator not admitted");std::thread::sleep(Duration::from_millis(10));
        }
        let mut manual=TaskManualRuntime::new(&project,guard)?;
        let review=manual.prepare(&task,revision,&profile.id,profile.revision)?;
        let epoch=manual.start(review,true,|_|None)?;
        let deadline=Instant::now()+Duration::from_secs(15);
        let view=loop{let v=manual.status()?;if v.can_send(){break v}
            ensure!(Instant::now()<deadline,"Actual manual actor not ready");std::thread::sleep(Duration::from_millis(10));};
        assert!(coordinator.fresh_turn_ready(&sessions,true));
        let hold=coordinator.send(&sessions,"Hold logical turn".into(),true)?;
        // Do not poll the sole Coordinator host yet. This holds the actual
        // pending XML load call at physical Ready, where naive phase-only
        // reminder admission would consume the one-shot notification.
        let deadline=Instant::now()+Duration::from_secs(15);
        while !coordinator.status(&sessions).is_some_and(|s|s.phase==SessionPhase::Ready&&s.completed_turn==Some(hold))
            ||sessions.xml_pending_call(coordinator.id(),hold).is_none(){
            ensure!(Instant::now()<deadline,"XML pending tool review unavailable");std::thread::sleep(Duration::from_millis(10));
        }
        assert!(!coordinator.fresh_turn_ready(&sessions,true));
        assert!(!coordinator.fresh_turn_ready(&sessions,false));
        let request=manual.request_reclaim(view,&mut store,&coordinator,&sessions,"Revisit prior task".into(),true)?;
        assert_eq!(request.request.manual_session_epoch,epoch);
        assert!(manual.poll_reclaim(&mut store,&coordinator,&sessions)?.is_none());
        assert_eq!(coordinator.status(&sessions).unwrap().completed_turn,Some(hold));
        assert_eq!(store.exact_reclaim(&project,&snapshot,&request.request.request_id)?.state,ReclaimState::Requested);
        let deadline=Instant::now()+Duration::from_secs(20);let mut sent=vec![];let mut consumed=None;
        while consumed.is_none()||sessions.logical_terminal(coordinator.id()).is_none_or(|r|sent.first().is_none_or(|t|r.final_turn.is_none_or(|x|x<*t))){
            coordinator.poll(&mut store,&mut sessions)?;
            if let Some(update)=manual.poll_reclaim(&mut store,&coordinator,&sessions)?{
                match update{
                    ManualReclaimUpdate::Sent{request_id,turn}=>{assert_eq!(request_id,request.request.request_id);assert!(turn>hold&&sent.is_empty());sent.push(turn);},
                    ManualReclaimUpdate::Resolved(record)=>{assert!(consumed.is_none());consumed=Some(record);},
                }
            }
            ensure!(Instant::now()<deadline,"Actual XML reclaim did not complete");std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(sent.len(),1);assert_eq!(sessions.logical_terminal(coordinator.id()).unwrap().reason,TerminalReason::Completed);
        let pending=store.snapshot()?.tasks[0].clone();assert_eq!(pending.status,TaskStatus::Pending);assert!(pending.active_run.is_none());
        assert!(matches!(consumed.unwrap().state,ReclaimState::Consumed{pending_revision,..} if pending_revision==pending.revision));
        // Read the actual journal under its sole writer's control, keeping
        // only synthetic fixture evidence. Exact claimed XML receipt, no
        // model-provided native/owner receipt, one Decide + one Consume.
        let db=rusqlite::Connection::open_with_flags(control.join("study-scheduler.sqlite3"),rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        let mut stmt=db.prepare("SELECT body FROM scheduler_events ORDER BY seq")?;
        let mut counts=(0,0);let mut receipt_turn=0;let mut old_call=None;
        for row in stmt.query_map([],|r|r.get::<_,String>(0))?{
            let value:serde_json::Value=serde_json::from_str(&row?)?;
            if value["kind"]!="handoff"||value["operation"]["id"]!=request.request.request_id{continue}
            let step=&value["operation"]["step"];
            let step_name=step.get("step").and_then(|v|v.as_str()).unwrap_or_default();
            if step_name=="decide"{
                counts.0+=1;let origin=&step["control"];
                assert!(origin["xml"]["permit_sequence"].as_u64().is_some_and(|v|v>0));
                assert!(origin.get("native").is_none());receipt_turn=origin["turn"].as_u64().unwrap();
                old_call=Some(litshop_plugins::research_xml::XmlToolCall{name:"decide_task_reclaim".into(),id:"reclaim-6".into(),
                    arguments:serde_json::json!({"request_id":request.request.request_id,"expected_request_revision":step["expected"],
                        "expected_main_revision":step["coordinator_revision"],"approved":true,"reason":"Re-review before fresh dispatch"})});
            }else if step_name=="consume"{counts.1+=1;}
        }
        assert_eq!(counts,(1,1));assert!(receipt_turn>=sent[0]);drop(stmt);drop(db);
        assert!(sessions.xml_authorize_tool(coordinator.id(),&old_call.context("Actual XML decision frame missing")?).is_err(),"Consumed XML permit cannot be claimed again");
        assert!(manual.poll_reclaim(&mut store,&coordinator,&sessions)?.is_none());
        manual.shutdown()?;coordinator.close(&sessions)?;
        let deadline=Instant::now()+Duration::from_secs(15);
        while !coordinator.finished(){coordinator.poll(&mut store,&mut sessions)?;
            ensure!(Instant::now()<deadline,"Actual XML Coordinator not reaped");std::thread::sleep(Duration::from_millis(10));}
        drop(store);let reopened=StudyStore::open(&control)?;
        assert_eq!(reopened.snapshot()?.tasks[0],pending);Ok(())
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
        fs::write(&peer,r#"import json,sys,os,time
ext="litshop.researchTools"
gate=sys.argv[1]
def wait_file(suffix):
 deadline=time.monotonic()+8
 while not os.path.exists(gate+suffix):
  assert time.monotonic()<deadline,"manual fixture gate expired"
  time.sleep(.01)
def emit(payload): print(json.dumps(dict(jsonrpc="2.0",**payload)),flush=True)
def reply(r,result): emit(dict(id=r["id"],result=result))
def call(turn,number,name,args,ok=True):
 emit(dict(id=1000+number,method="_litshop/research/call",params=dict(sessionId="manual-fixture",turnId=turn,callId="reclaim-"+str(number),name=name,arguments=args)))
 answer=json.loads(sys.stdin.readline());assert answer["id"]==1000+number
 if not ok: assert "error" in answer;return None
 assert "result" in answer,answer
 return answer["result"]["value"]
r=json.loads(sys.stdin.readline());assert r["method"]=="initialize";reply(r,{"protocolVersion":1,"agentCapabilities":{"sessionCapabilities":{"systemPrompt":{}},"_meta":{ext:{"version":1},"litshop.contextBreakdown":{"version":1}},"quota":{},"promptCapabilities":{"image":True,"audio":False}}})
r=json.loads(sys.stdin.readline());assert r["method"]=="session/new"
is_coordinator=ext in r["params"].get("_meta",{})
def update(kind,**fields):
 emit(dict(method="session/update",params=dict(sessionId="manual-fixture",update=dict(sessionUpdate=kind,**fields))))
def option(id,name,category,value,choices):
 return dict(id=id,name=name,category=category,type="select",currentValue=value,options=[dict(value=v,name=n) for v,n in choices])
def choices(model):
 return [option("model","Model","model",model,[("gpt-4.1","Coordinator Model" if is_coordinator else "Manual Model First"),("gpt-4.1-mini","Manual Model Second")]),
  option("effort","Reasoning","thought_level","high",[("high","High")]),
  option("contextWindow","Context","context_window","200k",[("200k","200k")]),
  option("maxOutputTokens","Output","max_output_tokens","16k",[("16k","16k")])]
def observe(used,size,percent,balance):
 update("usage_update",used=used,size=size,_meta={"litshop.contextBreakdown":dict(version=1,tools=3,conversation=10,systemPrompt=4,mcp=2)})
 emit(dict(method="quota/status_update",params=dict(pools=[dict(poolId="private-manual-pool",label="Budget",meters=[
  dict(meterId="private-manual-window",label="Window",usedPercent=percent,window="PT5H"),
  dict(meterId="private-manual-balance",label="Balance",remaining=balance,unit="USD")])])))

if is_coordinator:
 assert {x["name"] for x in r["params"]["_meta"][ext]["tools"]}=={"load","call_loaded"}
else:
 assert "systemPrompt" not in r["params"]
reply(r,{"sessionId":"manual-fixture","configOptions":choices("gpt-4.1")})
emit(dict(method="session/update",params=dict(sessionId="foreign",update=dict(sessionUpdate="usage_update",used=999,size=1000))))
if is_coordinator: observe(900,1000,80,99.0)
else: observe(50,200000,42.0,12.25)
for line in sys.stdin:
 r=json.loads(line)
 if r["method"]=="session/prompt":
  text="".join(x.get("text","") for x in r["params"]["prompt"])
  if is_coordinator:
   turn=r["params"]["_meta"][ext]["turnId"]
   call(turn,1,"load",{"name":"list_task_reclaims"})
   call(turn,2,"load",{"name":"decide_task_reclaim"})
   page=call(turn,3,"list_task_reclaims",{"after":0,"limit":8})
   assert len(page["requests"])==1,page
   item=page["requests"][0]
   args={"request_id":item["request_id"],"expected_request_revision":item["request_revision"],"expected_main_revision":page["main_revision"],"approved":True,"reason":"Re-review before new dispatch"}
   decision=call(turn,4,"decide_task_reclaim",{**args,"expected_request_revision":0},False)
   decision=call(turn,5,"decide_task_reclaim",args)
   assert decision["status"]=="approved" and not decision["dispatched"],decision
   call(turn,6,"decide_task_reclaim",args,False)
   text="actual Coordinator tool decision"
  else:
   assert "NEVER_REPLAY_OLD_TASK" not in text and "Original result" not in text
  emit(dict(method="session/update",params=dict(sessionId="manual-fixture",update=dict(sessionUpdate="agent_message_chunk",content=dict(type="text",text="actual response "+text)))))
  if not is_coordinator:
   # This wrong session update comes before the actual terminal response.
   # The completed-view assertion below proves it never replaced our context.
   emit(dict(method="session/update",params=dict(sessionId="foreign",update=dict(sessionUpdate="usage_update",used=999,size=1000))))
   update("token_usage",usage=dict(totalTokens=30,inputTokens=20,outputTokens=10,cachedReadTokens=0,cachedWriteTokens=0))
   time.sleep(.03)
  reply(r,{"stopReason":"end_turn"})
 elif r["method"]=="session/set_config_option":
  assert not is_coordinator and r["params"]["configId"]=="model" and r["params"]["value"]=="gpt-4.1-mini"
  with open(gate+".pending","w") as f:f.write("actual")
  wait_file(".release")
  reply(r,{"configOptions":choices("gpt-4.1-mini")})
  wait_file(".report")
  observe(75,128000,18.0,5.5)
 elif r["method"]=="session/cancel": pass
 else: raise ValueError(r["method"])
"#)?;
        let mut profile=AgentProfile::new("Manual fixture".into(),Path::new("/usr/bin/python3").canonicalize()?)?;
        let gate=root.join("manual-telemetry");
        profile.args=vec![peer.to_str().unwrap().into(),gate.to_str().unwrap().into()];profile.timeout_seconds=10;
        profile.research_access=litshop_plugins::agent_profiles::ResearchAccess::ReadWrite;
        profile.research_transport=litshop_plugins::agent_profiles::ResearchTransport::Native;
        profile.research_tools=Some(std::collections::BTreeSet::from([litshop_plugins::todo_wire::DELEGATE.into()]));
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
        let ready=wait(&mut runtime,|v|v.can_send()&&v.telemetry.as_ref().is_some_and(|t|t.context.is_some()&&t.quota.is_some()))?;
        let telemetry=ready.telemetry.as_ref().context("Exact manual telemetry unavailable")?;
        assert_eq!(telemetry.model.as_deref(),Some("Manual Model First"));
        assert_eq!(telemetry.effort.as_deref(),Some("High"));
        assert_eq!(telemetry.context_tier.as_deref(),Some("200k"));assert_eq!(telemetry.output_tier.as_deref(),Some("16k"));
        assert_eq!(telemetry.context.as_ref().map(|c|(c.used,c.size)),Some((50,200000)));
        let breakdown=telemetry.context.as_ref().unwrap().breakdown.as_ref().unwrap();
        assert_eq!((breakdown.tools,breakdown.conversation,breakdown.system_prompt,breakdown.mcp),(Some(3),Some(10),Some(4),Some(2)));
        assert_eq!(telemetry.quota.as_ref().unwrap().pools[0].meters[1].remaining,Some(12.25));
        assert!(telemetry.average_wall_tps.is_none()&&!telemetry.cache_warning);
        // Actual held local session: any mismatched epoch or launch binding
        // is ineligible even if every other observation is byte-identical.
        let actor=runtime.actor.as_ref().unwrap();let mut wrong=runtime.sessions.status(&actor.header.chat.id).unwrap();
        wrong.session_epoch=Uuid::new_v4().to_string();
        assert!(runtime.composer_telemetry(actor,&wrong,true).is_none());
        let mut wrong=runtime.sessions.status(&actor.header.chat.id).unwrap();
        wrong.binding.executable_sha256="0".repeat(64);
        assert!(runtime.composer_telemetry(actor,&wrong,true).is_none());
        let newer=runtime.status()?;
        assert!(runtime.control(ready,ManualAction::Send("stale".into()),true).is_err());
        assert!(runtime.control(newer,ManualAction::Send("consumed".into()),true).is_err());
        let ready=runtime.status()?;
        let receipt=runtime.control(ready,ManualAction::Send("真实手工对话".into()),true)?;
        assert!(receipt.history_persisted&&receipt.admitted_turn.is_some());
        let complete=wait(&mut runtime,|v|v.can_send()&&v.header.chat.message_count==2)?;
        let id=complete.header.chat.id.clone();assert!(complete.preview.is_empty());
        assert_eq!(history.current(&task,revision)?,Some(complete.header.clone()));
        let page=history.page(&id,complete.header.chat.revision,ChatMessageCursor::default(),8)?.unwrap();
        assert_eq!(page.chunks[0].text,"真实手工对话");assert!(page.chunks[1].text.contains("actual response"));
        let turns=history.turns(&id,0,8)?;assert_eq!(turns[0].epoch,epoch);assert_eq!(turns[0].outcome,"completed");
        let observed=complete.telemetry.as_ref().context("Actual completed manual telemetry absent")?;
        assert!(observed.average_wall_tps.is_some_and(|n|n.is_finite()&&n>0.));
        assert_eq!(observed.context.as_ref().map(|c|(c.used,c.size)),Some((50,200000)),"Foreign session update must not overwrite current context");
        // Test-only existing exact configuration path on this actor, not a
        // production Manual model-set action or a Coordinator session.
        runtime.sessions.set_config_option(&id,observed.config_revision,"model",litshop_plugins::agent_profiles::ConfigValue::Select("gpt-4.1-mini".into()))?;
        let deadline=Instant::now()+Duration::from_secs(5);
        while !gate.with_extension("pending").exists(){
            runtime.status()?;ensure!(Instant::now()<deadline,"Actual manual config pending unavailable");std::thread::sleep(Duration::from_millis(10));
        }
        let pending_view=runtime.status()?;assert_eq!(pending_view.epoch,epoch);
        let pending=pending_view.telemetry.context("Manual pending telemetry unavailable")?;
        assert!(pending.config_pending&&pending.model.is_none()&&pending.context.is_none()&&pending.quota.is_none()&&pending.average_wall_tps.is_none());
        fs::write(gate.with_extension("release"),b"actual release")?;
        let changed=wait(&mut runtime,|v|v.telemetry.as_ref().is_some_and(|t|!t.config_pending&&t.model.as_deref()==Some("Manual Model Second")))?;
        let changed=changed.telemetry.unwrap();
        assert!(changed.context.is_none()&&changed.quota.is_none()&&changed.cache_warning&&changed.average_wall_tps.is_none());
        fs::write(gate.with_extension("report"),b"actual report")?;
        let fresh=wait(&mut runtime,|v|v.can_send()&&v.telemetry.as_ref().is_some_and(|t|t.context.is_some()&&t.quota.is_some()))?;
        let report=fresh.telemetry.as_ref().unwrap();assert_eq!(report.context.as_ref().map(|c|(c.used,c.size)),Some((75,128000)));
        assert_eq!(report.quota.as_ref().unwrap().pools[0].meters[1].remaining,Some(5.5));
        assert!(report.cache_warning&&report.average_wall_tps.is_none());
        runtime.control(fresh,ManualAction::Close,true)?;
        assert!(runtime.projection(Uuid::new_v4())?.telemetry.is_none());
        let closed=wait(&mut runtime,|v|v.worker_reaped)?;assert!(closed.telemetry.is_none());
        assert_eq!(store.dashboard()?,old);
        let review=runtime.prepare(&task,revision,&profile.id,profile.revision)?;
        assert_eq!(review.prior().unwrap().chat.id,id);
        let fresh=runtime.start(review,true,|_|None)?;assert_ne!(fresh,epoch);
        let ready=wait(&mut runtime,|v|v.can_send()&&v.telemetry.as_ref().is_some_and(|t|t.context.is_some()&&t.quota.is_some()))?;
        let reopened=ready.telemetry.as_ref().unwrap();
        assert_eq!(ready.epoch,fresh);
        assert_eq!(reopened.model.as_deref(),Some("Manual Model First"));
        assert_eq!(reopened.context.as_ref().map(|c|(c.used,c.size)),Some((50,200000)));
        assert!(reopened.average_wall_tps.is_none()&&!reopened.cache_warning);
        assert_eq!(ready.header.chat.message_count,closed.header.chat.message_count);
        let receipt=runtime.control(ready,ManualAction::Send("second epoch".into()),true)?;
        assert!(receipt.history_persisted);
        let complete=wait(&mut runtime,|v|v.can_send()&&v.header.chat.message_count==4)?;
        assert_eq!(history.epochs(&id,8)?.len(),2);
        assert_eq!(store.dashboard()?,old);
        // Existing scheduler explicitly invalidates the task, independently of
        // this manual actor. Old manual history remains visible; no new send.
        store.invalidate(&task,revision,"Owner invalidation")?;
        assert!(runtime.projection(Uuid::new_v4())?.telemetry.is_none(),"Exact source revoked before the worker reap");
        assert!(runtime.control(complete,ManualAction::Send("no stale task".into()),true).is_err());
        assert!(wait(&mut runtime,|v|v.worker_reaped)?.telemetry.is_none());
        assert_eq!(history.list(&task,0,10)?[0].chat.message_count,4);
        assert_eq!(store.snapshot()?.tasks[0].status,TaskStatus::Invalidated);

        let archived_task=task.clone();let archived_revision=revision;let archived_id=id.clone();
        let original=history.list(&archived_task,0,10)?[0].clone();
        let original_messages=history.page(&archived_id,original.chat.revision,ChatMessageCursor::default(),10)?.unwrap().chunks;
        let original_epochs=history.epochs(&archived_id,10)?;let original_turns=history.turns(&archived_id,0,10)?;

        // A distinct eligible terminal task and actual live Coordinator.
        // The fixture now drives actual native ACP load/list/decision calls
        // and consumes the resulting accepted model receipt without a second
        // owner approval.
        use crate::{study_project::StudyAgentRole,study_scheduler::MainWorkflowSelection};
        let p=project.snapshot()?;
        let p=project.declare_agent(p.generation,StudyAgentRole::Coordinator,"Coordinator",&profile.id,&profile.name)?;
        let binding=p.agent_bindings.iter().find(|b|b.role==StudyAgentRole::Coordinator).unwrap().id.clone();
        let task=store.add_task(TaskSpec{prompt_config:None,title:"Reclaimable".into(),prompt:"Original task".into(),dependencies:vec![],parent_id:None})?;
        let pending=store.snapshot()?.tasks.iter().find(|t|t.id==task).unwrap().revision;
        let claim=store.claim_ready(1,&[(task.clone(),pending)].into_iter().collect())?.remove(0);
        store.mark_running(&task,&claim.run_id)?;store.finish(&task,&claim.run_id,TaskStatus::Succeeded,"Old output")?;
        let revision=store.snapshot()?.tasks.iter().find(|t|t.id==task).unwrap().revision;
        // Native owner entry point shares the existing sole StudyRunner.
        use crate::{study_runner::StudyRunner,native_research_owner::NativeResearchNotice};
        let mut runner=StudyRunner::new_with_result_guard(store,2,ResultGuard::default())?;
        let review=runner.prepare_native_coordinator(&project,&binding,MainWorkflowSelection{metadata:false,checklist:false,delegate:true,result_proposal:false})?;
        runner.start_native_coordinator(review,true)?;
        let deadline=Instant::now()+Duration::from_secs(15);
        loop{
            runner.poll()?;
            if runner.native_coordinator_status()?.is_some_and(|v|v.can_send()){break}
            ensure!(Instant::now()<deadline,"Fixture Coordinator not Ready");std::thread::sleep(Duration::from_millis(20));
        }
        let review=runner.prepare_native_manual(&project,&task,revision,&profile.id,profile.revision)?;
        let manual_epoch=runner.start_native_manual(review,true,|_|None)?;
        let deadline=Instant::now()+Duration::from_secs(15);
        let coord=loop{
            runner.poll()?;
            if let Some(v)=runner.native_coordinator_status()?.filter(|v|v.telemetry.as_ref().is_some_and(|t|t.context.is_some())){break v;}
            ensure!(Instant::now()<deadline,"Actual distinct Coordinator observation unavailable");std::thread::sleep(Duration::from_millis(10));
        };
        let t=coord.telemetry.as_ref().unwrap();assert_eq!(t.model.as_deref(),Some("Coordinator Model"));
        assert_eq!(t.context.as_ref().map(|c|(c.used,c.size)),Some((900,1000)));
        let deadline=Instant::now()+Duration::from_secs(5);
        let manual=loop{
            runner.poll()?;let v=runner.native_manual_status()?;
            if v.can_send()&&v.telemetry.as_ref().is_some_and(|t|t.context.is_some()&&t.quota.is_some()){break v;}
            ensure!(Instant::now()<deadline,"Actual distinct Manual observation unavailable");std::thread::sleep(Duration::from_millis(10));
        };
        assert_ne!(manual.epoch,coord.epoch);
        let t=manual.telemetry.as_ref().unwrap();assert_eq!(t.model.as_deref(),Some("Manual Model First"));
        assert_eq!(t.context.as_ref().map(|c|(c.used,c.size)),Some((50,200000)));
        let abandoned=runner.native_manual_request_reclaim(manual,"Abandoned old manual epoch request".into(),true)?;
        let view=runner.native_manual_status()?;
        runner.native_manual_control(view,ManualAction::Close,true)?;
        let deadline=Instant::now()+Duration::from_secs(15);
        loop{
            runner.poll()?;
            assert!(runner.native_owner_notices().is_empty(),"Cancelled old reclaim must not auto-deliver");
            if runner.native_manual_status()?.worker_reaped{break}
            ensure!(Instant::now()<deadline,"Old manual actor not reaped");std::thread::sleep(Duration::from_millis(20));
        }
        let review=runner.prepare_native_manual(&project,&task,revision,&profile.id,profile.revision)?;
        let new_epoch=runner.start_native_manual(review,true,|_|None)?;
        assert_ne!(new_epoch,manual_epoch);
        let deadline=Instant::now()+Duration::from_secs(15);
        let manual=loop{
            runner.poll()?;let view=runner.native_manual_status()?;
            if view.can_send(){break view}
            ensure!(Instant::now()<deadline,"New manual actor not Ready");std::thread::sleep(Duration::from_millis(20));
        };
        let requested=runner.native_manual_request_reclaim(manual,"Revisit prior task".into(),true)?;
        assert_eq!(requested.request.manual_session_epoch,new_epoch);
        assert_ne!(requested.request.request_id,abandoned.request.request_id);
        let deadline=Instant::now()+Duration::from_secs(15);
        let mut admitted=false;
        let consumed=loop{
            runner.poll()?;
            let mut decision=None;
            for notice in runner.native_owner_notices(){
                match notice{
                    NativeResearchNotice::Reclaim(ManualReclaimUpdate::Sent{request_id,turn})=>{
                        assert_eq!(request_id,requested.request.request_id);assert!(turn>0);admitted=true;
                    },
                    NativeResearchNotice::Reclaim(ManualReclaimUpdate::Resolved(record))=>decision=Some(record),
                    _=>anyhow::bail!("Native owner runtime reported failure"),
                }
            }
            if let Some(record)=decision{break record}
            ensure!(Instant::now()<deadline,"Actual Coordinator decision/consume not complete");
            std::thread::sleep(Duration::from_millis(20));
        };
        assert!(admitted);
        let pending=runner.snapshot()?.tasks.into_iter().find(|t|t.id==task).unwrap();
        assert_eq!(pending.status,TaskStatus::Pending);assert!(pending.active_run.is_none());
        assert!(matches!(consumed.state,ReclaimState::Consumed{pending_revision,..} if pending_revision==pending.revision));
        let deadline=Instant::now()+Duration::from_secs(15);
        loop{
            runner.poll()?;if runner.native_manual_status()?.worker_reaped{break}
            ensure!(Instant::now()<deadline,"Manual actor not reaped");std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(history.list(&task,0,10)?.len(),1);
        assert!(runner.native_owner_notices().is_empty());
        runner.shutdown()?;
        let deadline=Instant::now()+Duration::from_secs(15);
        while runner.native_owner_live(){runner.poll()?;
            ensure!(Instant::now()<deadline,"Fixture native research owner not reaped");std::thread::sleep(Duration::from_millis(20));}
        drop(runner);
        // Actual archive entry point, including manual history from a task
        // which was invalidated and from an old project generation.
        let mut lib=litshop_core::Library::open(&library)?;
        let package=root.join("whole.research");
        let freeze=crate::agent_chat_catalog::hold_manual_activity(&project)?;
        assert!(crate::research_archive::export_research(&lib,&project,&package,&||true).is_err());
        assert!(!package.exists());drop(freeze);
        let review=crate::research_archive::export_research(&lib,&project,&package,&||true)?;
        let mut zip=zip::ZipArchive::new(fs::File::open(&package)?)?;
        let member=zip.by_name("control/manual-history.sqlite3")?;
        let portable=root.join("inspect-manual.sqlite3");let mut out=fs::File::create_new(&portable)?;
        std::io::copy(&mut {member},&mut out)?;drop(out);drop(zip);
        let db=rusqlite::Connection::open(&portable)?;
        let columns=db.prepare("PRAGMA table_info(epoch)")?.query_map([],|r|r.get::<_,String>(1))?.collect::<rusqlite::Result<Vec<_>>>()?;
        assert_eq!(columns,vec!["id","epoch","state","opened_ms","ended_ms"]);drop(db);
        let restored_device=root.join("restored-device");fs::create_dir(&restored_device)?;
        let restored=crate::research_archive::restore_research_into_device(&mut lib,&package,&root.join("restored"),&review.sha256,&restored_device,&||true,&mut |_|{})?;
        let restored_history=TaskManualHistory::open(&restored)?;
        let recovered=restored_history.list(&archived_task,0,10)?[0].clone();
        assert_eq!(recovered.source,original.source);assert_eq!(recovered.source.task_revision,archived_revision);
        assert_eq!(recovered.chat.id,archived_id);assert_eq!(recovered.chat.revision,original.chat.revision);
        assert_eq!(recovered.chat.project.as_ref().unwrap().root,restored.root());
        assert_eq!(restored_history.page(&archived_id,recovered.chat.revision,ChatMessageCursor::default(),10)?.unwrap().chunks,original_messages);
        assert_eq!(restored_history.epochs(&archived_id,10)?,original_epochs);
        assert_eq!(restored_history.turns(&archived_id,0,10)?,original_turns);
        let check=StudyStore::open(&restored.root().join("schedule"))?;
        assert_eq!(check.snapshot()?.tasks.iter().find(|r|r.id==archived_task).unwrap().status,TaskStatus::Invalidated);
        assert_eq!(check.snapshot()?.tasks.iter().find(|r|r.id==task).unwrap().status,TaskStatus::Pending);
        Ok(())
    }
}
