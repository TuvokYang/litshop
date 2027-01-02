//! Actual owner quick-assistant bridge. One worker owns the sole
//! QuickAssistantConversation, configured-profile lease, and reviewed
//! launch. The native overlay receives only bounded verified projections.
//! No UI render, avatar click, or polling path contacts a provider or
//! creates a chat; only explicit reviewed owner commands do.
use super::quick_assistant_ui::*;
use anyhow::{Context,Result,ensure};
use litshop_plugins::{
    acp::AcpConnectFailure,acp_sessions::{SessionStatus,SessionPhase},
    agent_profiles::{AgentRegistry,AgentProfile,AgentRoleKind,AgentLaunchReview,ProfileUseLease,ConfigValue,default_registry_path},
    execution_result_guard::ResultGuard,
};
use litshop_research::quick_assistant_lifecycle::{QuickAssistantConversation,QuickAssistantHost,QuickAssistantPhase as OwnerPhase};
use litshop_research::quick_assistant_materials::{QuickMaterialDraft,QuickMaterialReview};
use std::{path::PathBuf,sync::{Arc,Mutex,mpsc,atomic::{AtomicBool,Ordering}},thread,time::{Duration,Instant}};
use uuid::Uuid;

const MAX_VIEW_MESSAGES:usize=256;
const MAX_VIEW_BYTES:usize=1024*1024;
const POLL_MS:u64=80;

struct Command{view:QuickAssistantViewKey,request:Uuid,action:QuickAssistantAction}
pub(super) struct NativeQuickAssistantPort{
    panel:Uuid,sender:mpsc::SyncSender<Command>,
    projection:Arc<Mutex<QuickAssistantSnapshot>>,last:Option<QuickAssistantSnapshot>,
    close:Arc<AtomicBool>,retirement:Arc<QuickWorkerRetirement>,
}
impl NativeQuickAssistantPort{
    #[cfg(test)]
    pub(super) fn spawn(panel:Uuid,guard:ResultGuard)->Result<Self>{Self::spawn_inner(panel,guard,None)}
    pub(super) fn spawn_with_library(panel:Uuid,guard:ResultGuard,library:PathBuf)->Result<Self>{Self::spawn_inner(panel,guard,Some(library))}
    fn spawn_inner(panel:Uuid,guard:ResultGuard,library:Option<PathBuf>)->Result<Self>{
        let (sender,receiver)=mpsc::sync_channel(1);
        let initial=empty(panel);
        let projection=Arc::new(Mutex::new(initial.clone()));
        let close=Arc::new(AtomicBool::new(false));
        let retirement=Arc::new(QuickWorkerRetirement::default());
        let worker_projection=projection.clone();let worker_close=close.clone();let worker_retirement=retirement.clone();
        let title=crate::i18n::text("quick-assistant.title").to_owned();
        // No model or archive action here. Constructing the worker only
        // observes the ordinary configured profile registry.
        thread::Builder::new().name("litshop-quick-assistant-owner".into()).spawn(move||{
            let mut worker=Worker::new(panel,guard,title,initial,worker_projection,library);
            worker.run(receiver,&worker_close,&worker_retirement);
        })?;
        Ok(Self{panel,sender,projection,last:None,close,retirement})
    }
}
impl QuickAssistantUiPort for NativeQuickAssistantPort{
    fn snapshot(&mut self)->Result<QuickAssistantSnapshot>{
        match self.projection.try_lock(){
            Ok(value)=>{let value=value.clone();self.last=Some(value.clone());Ok(value)},
            Err(std::sync::TryLockError::WouldBlock)=>self.last.clone().context("Quick Assistant projection unavailable"),
            Err(std::sync::TryLockError::Poisoned(_))=>anyhow::bail!("Quick Assistant projection unavailable"),
        }
    }
    fn request(&mut self,view:QuickAssistantViewKey,request:Uuid,action:QuickAssistantAction)->QuickAssistantReceipt{
        if view.panel!=self.panel||self.close.load(Ordering::Acquire){return QuickAssistantReceipt::Rejected;}
        // try_send success is only mailbox acceptance. The correlated
        // worker acknowledgement follows actual admission/archive commit.
        match self.sender.try_send(Command{view,request,action}){
            Ok(())=>QuickAssistantReceipt::Queued,
            Err(_)=>QuickAssistantReceipt::Rejected,
        }
    }
    fn retire(&mut self,panel:Uuid,_reason:QuickAssistantRetire)->Result<()>{
        ensure!(panel==self.panel,"Quick Assistant panel changed");
        // Not a bounded mailbox operation: actual stop/reap cannot be lost
        // even if a Send command was waiting when the user closed the panel.
        self.close.store(true,Ordering::Release);Ok(())
    }
    fn retirement_watch(&self)->Arc<QuickWorkerRetirement>{self.retirement.clone()}
}
impl Drop for NativeQuickAssistantPort{
    fn drop(&mut self){self.close.store(true,Ordering::Release);}
}
fn empty(panel:Uuid)->QuickAssistantSnapshot{
    QuickAssistantSnapshot{panel,revision:1,phase:QuickAssistantPhase::Idle,messages:vec![],active_response:String::new(),model_label:None,
        context_used:None,context_size:None,can_edit:false,can_new:false,can_send:false,can_pause:false,profiles:vec![],launch_review:None,
        ack:None,archive:None,notice:None,history_truncated:false,live_incomplete:false,can_material:false,materials:vec![],material_review:None}
}
struct SavedProfile{alias:Uuid,profile:AgentProfile}
struct PreparedLaunch{id:Uuid,profile:AgentProfile,review:AgentLaunchReview,details:QuickLaunchDetails,deadline:Instant}
struct PreparedMaterial{id:Uuid,review:QuickMaterialReview,question:String}
struct DurableDisplay{chat:Uuid,revision:u64,messages:Vec<(bool,String)>,verified_at:Instant}
struct Worker{
    panel:Uuid,guard:ResultGuard,title:String,registry:Option<PathBuf>,profiles:Vec<SavedProfile>,selecting:bool,
    conversation:Option<QuickAssistantConversation>,prepared:Option<PreparedLaunch>,profile_lease:Option<ProfileUseLease>,
    status:Option<SessionStatus>,cached:Option<DurableDisplay>,uncertain:bool,cleanup_pending:bool,
    want_new:bool,notice:Option<QuickHostNotice>,ack:Option<QuickAck>,
    current:QuickAssistantSnapshot,projection:Arc<Mutex<QuickAssistantSnapshot>>,
    library:Option<PathBuf>,materials:Option<QuickMaterialDraft>,material_review:Option<PreparedMaterial>,
}
impl Worker{
    fn new(panel:Uuid,guard:ResultGuard,title:String,current:QuickAssistantSnapshot,projection:Arc<Mutex<QuickAssistantSnapshot>>,library:Option<PathBuf>)->Self{
        let mut this=Self{panel,guard,title,registry:default_registry_path().ok(),profiles:vec![],selecting:false,conversation:None,prepared:None,
            profile_lease:None,status:None,cached:None,uncertain:false,cleanup_pending:false,want_new:false,notice:None,ack:None,current,projection,library,materials:None,material_review:None};
        this.reload_profiles();this
    }
    fn reload_profiles(&mut self){
        self.profiles.clear();
        let result=self.registry.as_ref().context("No configured profile registry").and_then(|p|AgentRegistry::load(p));
        if let Ok(registry)=result{
            for profile in registry.reader_default(AgentRoleKind::Assistant).cloned(){
                if self.guard.check_bytes(profile.name.as_bytes()).is_ok()&&!profile.name.chars().any(unsafe_label_char){
                    self.profiles.push(SavedProfile{alias:Uuid::new_v4(),profile});
                }
            }
        }
        self.notice=Some(if self.profiles.is_empty(){QuickHostNotice::NoProfiles}else{QuickHostNotice::ChooseProfile});
    }
    fn begin_selection(&mut self){
        self.conversation=None;self.prepared=None;self.profile_lease=None;self.status=None;self.cached=None;self.materials=None;self.material_review=None;
        self.uncertain=false;self.cleanup_pending=false;self.want_new=false;self.selecting=true;
        self.reload_profiles();
    }
    fn stop(&mut self)->bool{
        self.prepared=None;self.selecting=false;self.materials=None;self.material_review=None;
        if let Some(conversation)=self.conversation.as_mut(){
            if conversation.request_stop().is_err(){self.uncertain=true;self.notice=Some(QuickHostNotice::ArchiveUncertain);return false;}
        }
        true
    }
    fn actual_poll(&mut self){
        if self.prepared.as_ref().is_some_and(|p|Instant::now()>=p.deadline){self.stop();self.notice=Some(QuickHostNotice::ReviewFailed);}
        else if self.prepared.as_ref().is_some_and(|p|launch_details(&p.review,&self.guard).ok().as_ref()!=Some(&p.details)){self.stop();self.notice=Some(QuickHostNotice::Withheld);}
        if self.material_review.as_ref().is_some_and(|r|self.conversation.as_ref().is_none_or(|c|!c.material_review_current(&r.review))){
            if let Some(r)=self.material_review.take(){let draft=r.review.cancel();self.materials=draft.display_safe(&self.guard).then_some(draft);}
            self.notice=Some(QuickHostNotice::MaterialReviewChanged);
        }
        if self.materials.as_ref().is_some_and(|d|!d.display_safe(&self.guard)){self.materials=None;self.notice=Some(QuickHostNotice::Withheld);}
        let Some(conversation)=self.conversation.as_mut()else{return;};
        // A final poll can physically reap the failed actor and return no
        // status. Preserve only the actual earlier typed failure, never its
        // stale model label/context telemetry.
        let prior_failure=conversation.actor_status().and_then(|s|s.connection_failure);
        match conversation.poll(){
            Ok(p)=>{
                self.status=p.actual_status;
                self.uncertain|=p.archive_uncertain;self.cleanup_pending=p.cleanup_pending;
                if let Some(f)=self.status.as_ref().and_then(|s|s.connection_failure).or(prior_failure){
                    self.notice=Some(match f{
                        AcpConnectFailure::AuthenticationRequired|AcpConnectFailure::AuthenticationUnavailable|AcpConnectFailure::AuthenticationDeclined|AcpConnectFailure::AuthenticationFailed=>QuickHostNotice::AuthenticationNeeded,
                        _=>QuickHostNotice::Failed,
                    });
                }
                if p.archive_uncertain{self.notice=Some(QuickHostNotice::ArchiveUncertain);}
                else if p.cleanup_pending{self.notice=Some(QuickHostNotice::CleanupPending);}
            }
            Err(_)=>{self.uncertain=true;self.notice=Some(QuickHostNotice::ArchiveUncertain);let _=conversation.request_stop();}
        }
        // Never release a running profile lease merely because the view
        // disappeared or a provider emitted a terminal status frame.
        if conversation.owned_worker_count()==0&&matches!(conversation.state().phase,OwnerPhase::ArchivePending|OwnerPhase::CleanupPending|OwnerPhase::Cleaned){
            self.profile_lease=None;
        }
        if self.want_new&&conversation.state().phase==OwnerPhase::Cleaned&&!self.uncertain{
            self.begin_selection();
        }
    }
    fn exact_profile(&self,expected:&AgentProfile)->Result<()>{
        let path=self.registry.as_ref().context("No configured profile registry")?;
        let current=AgentRegistry::load(path)?;
        ensure!(current.reader_default(AgentRoleKind::Assistant)==Some(expected),
            "Reviewed Assistant profile changed");
        Ok(())
    }
    fn prepare(&mut self,alias:Uuid,close:&AtomicBool)->QuickAckOutcome{
        if close.load(Ordering::Acquire)||!self.selecting||self.conversation.is_some(){return QuickAckOutcome::Rejected;}
        let Some(profile)=self.profiles.iter().find(|p|p.alias==alias).map(|p|p.profile.clone())else{return QuickAckOutcome::Rejected;};
        if self.exact_profile(&profile).is_err(){self.reload_profiles();self.notice=Some(QuickHostNotice::ProfileChanged);return QuickAckOutcome::Rejected;}
        if close.load(Ordering::Acquire){return QuickAckOutcome::Rejected;}
        self.selecting=false;
        // A specific owner-selected New + configured profile action permits
        // this local readonly quick chat row. Provider launch is still
        // prohibited until a second explicit review approval.
        let result=QuickAssistantHost::text_only(Uuid::new_v4(),true)
            .and_then(|host|QuickAssistantConversation::create(host,&self.title,self.guard.clone()));
        let conversation=match result{Ok(c)=>c,Err(_)=>{self.uncertain=true;self.notice=Some(QuickHostNotice::ArchiveUncertain);return QuickAckOutcome::Unconfirmed;}};
        let reviewed=conversation.review_launch(&profile).and_then(|review|{
            let details=launch_details(&review,&self.guard)?;
            Ok(PreparedLaunch{id:Uuid::new_v4(),profile,review,details,deadline:Instant::now()+Duration::from_secs(120)})
        });
        self.conversation=Some(conversation);
        match reviewed{
            Ok(review)=>{self.prepared=Some(review);self.notice=None;QuickAckOutcome::Accepted},
            Err(_)=>{self.notice=Some(QuickHostNotice::ReviewFailed);self.stop();QuickAckOutcome::Rejected},
        }
    }
    fn launch(&mut self,id:Uuid,approved:bool,close:&AtomicBool)->QuickAckOutcome{
        if close.load(Ordering::Acquire)||self.prepared.as_ref().is_none_or(|x|x.id!=id){return QuickAckOutcome::Rejected;}
        let prepared=self.prepared.take().unwrap();
        if Instant::now()>=prepared.deadline{self.stop();self.notice=Some(QuickHostNotice::ReviewFailed);return QuickAckOutcome::Rejected;}
        if !approved{return if self.stop(){self.notice=Some(QuickHostNotice::Stopped);QuickAckOutcome::Accepted}else{QuickAckOutcome::Unconfirmed};}
        if launch_details(&prepared.review,&self.guard).ok().as_ref()!=Some(&prepared.details){self.stop();self.notice=Some(QuickHostNotice::Withheld);return QuickAckOutcome::Rejected;}
        if self.exact_profile(&prepared.profile).is_err(){self.stop();self.notice=Some(QuickHostNotice::ProfileChanged);return QuickAckOutcome::Rejected;}
        let Some(registry)=self.registry.as_ref()else{self.stop();return QuickAckOutcome::Rejected;};
        let lease=match ProfileUseLease::shared_at(registry,&prepared.profile.id){
            Ok(v)=>v,Err(_)=>{self.stop();self.notice=Some(QuickHostNotice::ProfileChanged);return QuickAckOutcome::Rejected;}
        };
        let Some(conversation)=self.conversation.as_mut()else{return QuickAckOutcome::Rejected;};
        // Pin the original saved profile under its actual registry CAS.
        // review_launch changes only the private CWD projection, never the
        // configured profile. The SessionManager re-verifies binary/route.
        self.profile_lease=Some(lease);
        let mut entered_launch=false;
        let result=AgentRegistry::with_reviewed_profiles(registry,&[prepared.profile],||{
            ensure!(!close.load(Ordering::Acquire),"Quick Assistant view closed before launch admission");
            entered_launch=true;
            conversation.open_reviewed(prepared.review,true,|_|None)
        });
        // This text-only lane does not silently select an authentication
        // method. A typed auth-required observation directs the owner to
        // the existing Agent settings/login workflow.
        match result{
            Ok(())=>{self.notice=Some(QuickHostNotice::Opening);QuickAckOutcome::Accepted},
            Err(_) if !entered_launch=>{self.stop();self.notice=Some(QuickHostNotice::LaunchNotAdmitted);QuickAckOutcome::Rejected},
            Err(_)=>{self.notice=Some(QuickHostNotice::Failed);self.stop();QuickAckOutcome::Unconfirmed},
        }
    }
    fn send(&mut self,text:String,close:&AtomicBool)->QuickAckOutcome{
        let Some(conversation)=self.conversation.as_mut()else{return QuickAckOutcome::Rejected;};
        if close.load(Ordering::Acquire)||!conversation.can_send()||text.trim().is_empty(){return QuickAckOutcome::Rejected;}
        let Some(epoch)=conversation.state().epoch.clone()else{return QuickAckOutcome::Rejected;};
        // Shared host disclosure projection is the same credential policy
        // as ordinary native chats. Text only: aliases never resolve here.
        let projected=match self.guard.project_prompt(&text).and_then(|p|{self.guard.check_bytes(p.as_bytes())?;Ok(p)}){
            Ok(p)if !p.trim().is_empty()=>p,
            _=>{self.notice=Some(QuickHostNotice::Withheld);return QuickAckOutcome::Rejected;}
        };
        if close.load(Ordering::Acquire){return QuickAckOutcome::Rejected;}
        match conversation.send_text(&epoch,projected,true){
            Ok(_)=>{self.notice=None;QuickAckOutcome::Accepted},
            Err(_)=>{
                // A provider admission and the local append are separate
                // receipts. After entering send_text, failure is never
                // automatically replayed, even if the mailbox was admitted.
                self.uncertain=true;self.notice=Some(QuickHostNotice::ArchiveUncertain);
                let _=conversation.request_stop();QuickAckOutcome::Unconfirmed
            }
        }
    }
    fn pause(&mut self,close:&AtomicBool)->QuickAckOutcome{
        if close.load(Ordering::Acquire){return QuickAckOutcome::Rejected;}
        let Some(conversation)=self.conversation.as_mut()else{return QuickAckOutcome::Rejected;};
        let Some(status)=self.status.as_ref()else{return QuickAckOutcome::Rejected;};
        let Some(turn)=status.active_turn else{return QuickAckOutcome::Rejected;};
        if !conversation.can_pause()||conversation.state().epoch.as_deref()!=Some(status.session_epoch.as_str()){
            return QuickAckOutcome::Rejected;
        }
        if close.load(Ordering::Acquire){return QuickAckOutcome::Rejected;}
        // Only this exact physical actor/turn. A rejected stale cancel must
        // not stop the entire session, and a cancel receipt is not a result.
        match conversation.pause_turn(&status.session_epoch,turn,true){
            Ok(())=>{self.notice=Some(QuickHostNotice::Pausing);QuickAckOutcome::Accepted},
            Err(_)=>QuickAckOutcome::Rejected,
        }
    }
    fn add_material(&mut self,selection:QuickAssistantAction,close:&AtomicBool)->QuickAckOutcome{
        if close.load(Ordering::Acquire)||!self.current.can_material||self.material_review.is_some(){return QuickAckOutcome::Rejected;}
        let Some(root)=self.library.as_ref()else{return QuickAckOutcome::Rejected;};
        if self.materials.is_none(){
            match QuickMaterialDraft::new(root){Ok(d)=>self.materials=Some(d),Err(_)=>{self.notice=Some(QuickHostNotice::MaterialReviewChanged);return QuickAckOutcome::Rejected;}}
        }
        let draft=self.materials.as_mut().unwrap();
        let result=match selection{
            QuickAssistantAction::AddLiterature{unit,revision}=>draft.add_literature(&unit,revision,&self.guard),
            QuickAssistantAction::AddExcerpt(QuickExcerptSelection::Managed{unit,revision,attachment,version,sha256,range,quote})=>
                draft.add_managed_excerpt(&unit,revision,&attachment,version,&sha256,range,&quote,&self.guard),
            QuickAssistantAction::AddExcerpt(QuickExcerptSelection::Local{source,encoding,range,quote})=>
                draft.add_local_excerpt(source,encoding,range,&quote,&self.guard),
            _=>return QuickAckOutcome::Rejected,
        };
        if result.is_ok(){self.notice=None;QuickAckOutcome::Accepted}else{self.notice=Some(QuickHostNotice::MaterialReviewChanged);QuickAckOutcome::Rejected}
    }
    fn prepare_material(&mut self,question:String,close:&AtomicBool)->QuickAckOutcome{
        if close.load(Ordering::Acquire)||!self.current.can_material||self.material_review.is_some(){return QuickAckOutcome::Rejected;}
        let Some(draft)=self.materials.as_ref()else{return QuickAckOutcome::Rejected;};
        if draft.is_empty(){return QuickAckOutcome::Rejected;}
        // A correctable question/budget rejection must not consume the
        // selected draft. Full actual source/actor checks still consume it.
        if draft.validate_question(&question,&self.guard).is_err(){
            self.notice=Some(QuickHostNotice::MaterialQuestionRejected);return QuickAckOutcome::Rejected;
        }
        let Some(draft)=self.materials.take()else{return QuickAckOutcome::Rejected;};
        let Some(conversation)=self.conversation.as_ref()else{return QuickAckOutcome::Rejected;};
        match conversation.prepare_material_review(draft,&question){
            Ok(review)=>{self.material_review=Some(PreparedMaterial{id:Uuid::new_v4(),review,question});self.notice=None;QuickAckOutcome::Accepted},
            Err(_)=>{self.notice=Some(QuickHostNotice::MaterialReviewChanged);QuickAckOutcome::Rejected}
        }
    }
    fn finish_material_review(&mut self,id:Uuid,approved:bool,close:&Arc<AtomicBool>)->QuickAckOutcome{
        if close.load(Ordering::Acquire)||self.material_review.as_ref().is_none_or(|r|r.id!=id){return QuickAckOutcome::Rejected;}
        let review=self.material_review.take().unwrap();
        if !approved{
            let draft=review.review.cancel();self.materials=draft.display_safe(&self.guard).then_some(draft);
            self.notice=None;return QuickAckOutcome::Accepted;
        }
        let Some(conversation)=self.conversation.as_mut()else{return QuickAckOutcome::Rejected;};
        if !conversation.material_review_current(&review.review){self.notice=Some(QuickHostNotice::MaterialReviewChanged);return QuickAckOutcome::Rejected;}
        let digest=review.review.review_sha256().to_owned();
        let close=close.clone();
        let owner_current:litshop_plugins::acp::OwnedTurnGuard=Arc::new(move||!close.load(Ordering::Acquire));
        match conversation.send_material_review(review.review,&digest,true,owner_current){
            Ok(_)=>{self.notice=None;QuickAckOutcome::Accepted},
            Err(_)=>{
                if conversation.can_send(){self.notice=Some(QuickHostNotice::MaterialReviewChanged);QuickAckOutcome::Rejected}
                else{self.uncertain=true;self.notice=Some(QuickHostNotice::ArchiveUncertain);let _=conversation.request_stop();QuickAckOutcome::Unconfirmed}
            }
        }
    }
    fn command(&mut self,command:Command,close:&Arc<AtomicBool>){
        let outcome=if close.load(Ordering::Acquire)||command.view.panel!=self.panel||command.view.revision!=self.current.revision{
            QuickAckOutcome::Rejected
        }else{
            match command.action{
                QuickAssistantAction::NewConversation if self.current.can_new=>{
                    if self.conversation.as_ref().is_none_or(|c|c.state().phase==OwnerPhase::Cleaned){
                        self.begin_selection();QuickAckOutcome::Accepted
                    }else{
                        self.want_new=true;if self.stop(){QuickAckOutcome::Accepted}else{self.want_new=false;QuickAckOutcome::Unconfirmed}
                    }
                }
                QuickAssistantAction::SelectProfile(id)=>self.prepare(id,close),
                QuickAssistantAction::ApproveLaunch(id)=>self.launch(id,true,close),
                QuickAssistantAction::DenyLaunch(id)=>self.launch(id,false,close),
                QuickAssistantAction::Send(text) if self.current.can_send&&self.current.materials.is_empty()=>self.send(text,close),
                action@(QuickAssistantAction::AddLiterature{..}|QuickAssistantAction::AddExcerpt(_))=>self.add_material(action,close),
                QuickAssistantAction::RemoveMaterial(index) if self.current.can_material=>{
                    if self.materials.as_mut().is_some_and(|d|d.remove(index)){self.notice=None;QuickAckOutcome::Accepted}else{QuickAckOutcome::Rejected}
                },
                QuickAssistantAction::PrepareMaterial(question)=>self.prepare_material(question,close),
                QuickAssistantAction::ApproveMaterial(id)=>self.finish_material_review(id,true,close),
                QuickAssistantAction::DenyMaterial(id)=>self.finish_material_review(id,false,close),
                QuickAssistantAction::Pause if self.current.can_pause=>self.pause(close),
                _=>QuickAckOutcome::Rejected,
            }
        };
        self.ack=Some(QuickAck{request:command.request,outcome});
    }
    fn build_projection(&mut self)->QuickAssistantSnapshot{
        let mut out=empty(self.panel);out.revision=self.current.revision;out.ack=self.ack;out.notice=self.notice;
        let Some(conversation)=self.conversation.as_ref()else{
            out.can_new=!self.uncertain;
            if self.selecting&&!self.uncertain{out.profiles=self.profiles.iter().map(|p|QuickProfileChoice{id:p.alias,label:p.profile.name.clone()}).collect();}
            return out;
        };
        let state=conversation.state();
        if let Some(review)=self.prepared.as_ref(){
            out.phase=QuickAssistantPhase::AwaitingReview;
            out.launch_review=Some(QuickLaunchProjection{id:review.id,details:review.details.clone()});
        }else{
            out.phase=match state.phase{
                OwnerPhase::Created|OwnerPhase::Opening=>QuickAssistantPhase::Opening,
                OwnerPhase::Active if conversation.can_send()||self.status.as_ref().is_some_and(|s|s.phase==SessionPhase::Ready&&s.active_turn.is_none())=>QuickAssistantPhase::Ready,
                OwnerPhase::Active if self.status.as_ref().is_some_and(|s|s.phase==SessionPhase::Running)=>QuickAssistantPhase::Responding,
                OwnerPhase::Active=>QuickAssistantPhase::Opening,
                OwnerPhase::Stopping|OwnerPhase::ArchivePending|OwnerPhase::CleanupPending=>QuickAssistantPhase::Closing,
                OwnerPhase::Cleaned=>QuickAssistantPhase::Closed,
            };
            if !self.uncertain&&!self.cleanup_pending{
                out.can_send=out.phase==QuickAssistantPhase::Ready&&conversation.can_send();
                out.can_edit=out.can_send;
                out.can_new=matches!(out.phase,QuickAssistantPhase::Ready|QuickAssistantPhase::Closed);
                out.can_pause=out.phase==QuickAssistantPhase::Responding&&conversation.can_pause();
            }
            if out.phase==QuickAssistantPhase::Ready&&matches!(out.notice,Some(QuickHostNotice::Opening|QuickHostNotice::ChooseProfile|QuickHostNotice::Pausing)){
                out.notice=None;self.notice=None;
            }
        }
        if let Some(review)=self.material_review.as_ref(){
            if conversation.material_review_current(&review.review){
                out.materials=review.review.previews().cloned().collect();
                out.material_review=Some(QuickMaterialReviewProjection{id:review.id,question:review.question.clone(),visible:review.review.visible().to_owned()});
                out.can_send=false;out.can_edit=false;out.can_new=false;
            }
        }else{
            out.can_material=self.library.is_some()&&out.can_send&&conversation.can_review_materials();
            if let Some(draft)=self.materials.as_ref().filter(|d|d.display_safe(&self.guard)){out.materials=draft.previews().cloned().collect();}
        }
        if let Some(status)=self.status.as_ref().filter(|s|state.epoch.as_ref()==Some(&s.session_epoch)){
            if let Some(context)=status.usage.context.as_ref().filter(|v|v.size>0){out.context_used=Some(context.used);out.context_size=Some(context.size);}
            out.model_label=status.negotiated.as_ref().and_then(|c|c.reviewed_reader_model())
                .filter(|m|self.guard.check_bytes(m.as_bytes()).is_ok()).map(str::to_owned);
        }
        // Bounded durable projection, not reconstructed optimistic user
        // bubbles. Reuse only the exact verified revision; periodically
        // recheck the immutable row even if its revision has not advanced.
        let result=(||->Result<(String,bool)>{
            let revision=conversation.transcript_revision()?;
            if self.cached.as_ref().is_none_or(|v|v.chat!=state.chat_id||v.revision!=revision||v.verified_at.elapsed()>=Duration::from_secs(1)){
                let p=conversation.transcript_projection()?;
                ensure!(p.revision==revision,"Quick Assistant archive changed");
                self.cached=Some(DurableDisplay{chat:state.chat_id,revision,messages:p.messages,verified_at:Instant::now()});
            }
            let cache=self.cached.as_ref().context("No verified Quick Assistant transcript")?;
            for (_,text) in &cache.messages{self.guard.check_bytes(text.as_bytes())?;}
            let (live,gap)=conversation.observed_live_text()?;
            // No duplicated partial after an actual saved terminal. If the
            // provider stream had a gap, omit it until a full saved result.
            Ok((live,gap))
        })();
        match result{
            Ok((live,gap))=>{
                let cache=self.cached.as_ref().unwrap();
                out.archive=Some(QuickArchiveStamp{chat:cache.chat,revision:cache.revision});
                out.active_response=live;out.live_incomplete=gap;
                let (messages,truncated)=bounded_suffix(&cache.messages,out.active_response.len());
                out.messages=messages;out.history_truncated=truncated;
            }
            Err(_)=>{
                out.notice=Some(if self.uncertain{QuickHostNotice::ArchiveUncertain}else{QuickHostNotice::Withheld});
                out.can_send=false;out.can_edit=false;out.can_new=false;out.can_material=false;out.material_review=None;
            }
        }
        out
    }
    fn publish(&mut self){
        let mut next=self.build_projection();
        if next==self.current{return;}
        let Some(revision)=self.current.revision.checked_add(1)else{self.stop();self.uncertain=true;return;};
        next.revision=revision;
        if let Ok(mut shared)=self.projection.lock(){*shared=next.clone();}
        self.current=next;
    }
    fn run(&mut self,receiver:mpsc::Receiver<Command>,close:&Arc<AtomicBool>,retirement:&QuickWorkerRetirement){
        let mut closing=false;
        loop{
            if close.load(Ordering::Acquire)&&!closing{closing=true;self.want_new=false;self.stop();}
            self.actual_poll();
            if closing{
                self.publish();
                if self.conversation.as_ref().is_none_or(|c|c.owned_worker_count()==0
                    &&(c.state().phase==OwnerPhase::Cleaned||self.uncertain||self.cleanup_pending)){
                    let unresolved=self.uncertain||self.conversation.as_ref().is_some_and(|c|c.state().phase!=OwnerPhase::Cleaned);
                    retirement.unresolved.store(unresolved,Ordering::Release);
                    // At this point the actual manager owns no live worker.
                    // Unresolved archive/cleanup remains exactly unresolved.
                    self.conversation=None;self.prepared=None;self.profile_lease=None;
                    retirement.done.store(true,Ordering::Release);return;
                }
                thread::sleep(Duration::from_millis(POLL_MS));continue;
            }
            self.publish();
            match receiver.recv_timeout(Duration::from_millis(POLL_MS)){
                Ok(command)=>{
                    if close.load(Ordering::Acquire){continue;}
                    // Re-read actual actor state before consuming the view
                    // key; a stale UI projection cannot launch or send.
                    self.actual_poll();self.publish();
                    if !close.load(Ordering::Acquire){self.command(command,close);self.publish();}
                }
                Err(mpsc::RecvTimeoutError::Timeout)=>{}
                Err(mpsc::RecvTimeoutError::Disconnected)=>{closing=true;self.want_new=false;self.stop();}
            }
        }
    }
}
fn bounded_suffix(messages:&[(bool,String)],live_bytes:usize)->(Vec<QuickAssistantMessage>,bool){
    let mut remaining=MAX_VIEW_BYTES.saturating_sub(live_bytes);let mut out=Vec::new();
    for (human,text) in messages.iter().rev().take(MAX_VIEW_MESSAGES){
        if text.len()>remaining{break;}
        remaining-=text.len();out.push(QuickAssistantMessage{human:*human,text:text.clone()});
    }
    out.reverse();let truncated=out.len()!=messages.len();(out,truncated)
}
fn unsafe_label_char(c:char)->bool{
    c.is_control()||matches!(c,'\u{061c}'|'\u{200e}'|'\u{200f}'|'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
}
fn launch_details(review:&AgentLaunchReview,guard:&ResultGuard)->Result<QuickLaunchDetails>{
    let p=review.profile();
    // Retain the same complete original disclosure check, now with a
    // typed view instead of an opaque JSON blob handed to the renderer.
    let auxiliary=review.auxiliary_hashes().iter().map(|(path,hash)|serde_json::json!({"path":path,"sha256":hash})).collect::<Vec<_>>();
    let values=serde_json::json!({
        "configuration":p.name,"executable":review.program(),"sha256":review.sha256(),"arguments":p.args,
        "auxiliary":auxiliary,"environment references":p.environment_refs,"approved provider choices":p.config_choices,
        "route":review.network_summary(),"persistent agent authentication":p.persistent_auth_home,
    });
    guard.check_json(&values)?;
    let original=format!("{}\n{}",crate::i18n::text("quick-assistant.text-only-review"),serde_json::to_string_pretty(&values)?);
    ensure!(original.len()<=32*1024&&!original.chars().any(|c|unsafe_label_char(c)&&c!='\n'&&c!='\t'),"Quick Assistant launch review invalid or too large");
    guard.check_bytes(original.as_bytes())?;
    let exact_path=|path:&std::path::Path|->Result<String>{Ok(path.to_str().context("Reviewed executable path is not UTF-8")?.to_owned())};
    let details=QuickLaunchDetails{
        configuration:p.name.clone(),program_name:review.program().file_name().and_then(|v|v.to_str()).context("Missing reviewed executable name")?.to_owned(),
        program_path:exact_path(review.program())?,sha256:review.sha256().to_owned(),arguments:p.args.clone(),
        auxiliary:review.auxiliary_hashes().iter().map(|(path,sha)|Ok((exact_path(path)?,sha.clone()))).collect::<Result<Vec<_>>>()?,
        environment_refs:p.environment_refs.clone(),
        choices:p.config_choices.iter().map(|c|(c.id.clone(),match &c.value{ConfigValue::Select(s)=>QuickLaunchChoiceValue::Select(s.clone()),ConfigValue::Boolean(v)=>QuickLaunchChoiceValue::Boolean(*v)})).collect(),
        route:review.network_summary(),persistent_auth:p.persistent_auth_home,
    };
    ensure!(details.bounded(),"Quick Assistant typed review is too large");
    // The derived basename and all projected strings are separately
    // checked by the live owner-held guard; environment values never read.
    let projected=details.guard_value();
    guard.check_json(&projected)?;
    guard.check_bytes(&serde_json::to_vec(&projected)?)?;
    Ok(details)
}

#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn quick_bridge_suffix_never_invents_or_slices_a_message(){
        let messages=vec![(true,"old".repeat(MAX_VIEW_BYTES/3)),(false,"verified result".into()),(true,"next user".into())];
        let (rows,truncated)=bounded_suffix(&messages,10);
        assert!(truncated&&rows.len()==2);
        assert_eq!(rows[0],QuickAssistantMessage{human:false,text:"verified result".into()});
        assert_eq!(rows[1],QuickAssistantMessage{human:true,text:"next user".into()});
        assert!(bounded_suffix(&messages,MAX_VIEW_BYTES).0.is_empty());
    }
    #[test]fn queued_port_is_not_a_model_or_archive_receipt(){
        let panel=Uuid::new_v4();
        let (sender,receiver)=mpsc::sync_channel(1);
        let mut port=NativeQuickAssistantPort{panel,sender,projection:Arc::new(Mutex::new(empty(panel))),last:None,
            close:Arc::new(AtomicBool::new(false)),retirement:Arc::new(QuickWorkerRetirement::default())};
        let view=QuickAssistantViewKey{panel,revision:1};let request=Uuid::new_v4();
        assert!(matches!(port.request(view,request,QuickAssistantAction::Send("owner text".into())),QuickAssistantReceipt::Queued));
        assert!(port.snapshot().unwrap().ack.is_none());
        assert!(matches!(port.request(view,Uuid::new_v4(),QuickAssistantAction::Send("duplicate".into())),QuickAssistantReceipt::Rejected));
        assert_eq!(receiver.try_recv().unwrap().request,request);
        port.retire(panel,QuickAssistantRetire::ExplicitClose).unwrap();
        assert!(!port.retirement_watch().done.load(Ordering::Acquire));
        assert!(matches!(port.request(view,Uuid::new_v4(),QuickAssistantAction::NewConversation),QuickAssistantReceipt::Rejected));
    }
    /// Native view command path through the actual background owner, same
    /// actions as the compact @/+ controls. No provider contact until the
    /// original launch review and the distinct material review are approved.
    #[cfg(target_os="linux")]
    #[test]
    #[ignore="controlled local ACP; requires compiled native GUI test binary"]
    fn actual_native_quick_material_picker_review_send()->Result<()>{
        use std::{fs,process::Command};
        let temp=tempfile::tempdir()?;let root=temp.path().canonicalize()?;
        for folder in ["home","config","tmp"]{fs::create_dir(root.join(folder))?;}
        let child=Command::new(std::env::current_exe()?).env_clear().env("PATH","/usr/bin:/bin")
            .env("HOME",root.join("home")).env("XDG_CONFIG_HOME",root.join("config")).env("TMPDIR",root.join("tmp"))
            .env("LITSHOP_TEST_QUICK_MATERIAL_BRIDGE",&root)
            .args(["--exact","quick_assistant_bridge_ui::tests::actual_native_quick_material_child","--ignored","--nocapture"]).output()?;
        let stdout=String::from_utf8_lossy(&child.stdout);let stderr=String::from_utf8_lossy(&child.stderr);
        ensure!(child.status.success()&&stdout.contains("actual_native_quick_material_child ... ok"),"Controlled native material child failed: {stdout}\n{stderr}");
        Ok(())
    }
    #[cfg(target_os="linux")]
    #[test]
    #[ignore="isolated parent fixture only"]
    fn actual_native_quick_material_child()->Result<()>{
        use std::{fs,os::unix::fs::PermissionsExt};
        let root=PathBuf::from(std::env::var_os("LITSHOP_TEST_QUICK_MATERIAL_BRIDGE").context("Run isolated parent only")?);
        let registry_path=default_registry_path()?;
        ensure!(root.canonicalize()?==root&&registry_path==root.join("config/litshop/agent-profiles.json")&&!registry_path.exists()
            &&std::env::var_os("HOME")==Some(root.join("home").into_os_string())&&std::env::var_os("TMPDIR")==Some(root.join("tmp").into_os_string()),"Fixture not isolated");
        let library_root=root.join("library");let mut library=litshop_core::Library::open(&library_root)?;
        let unit=library.create("Selected paper")?;let file=root.join("not-sent-managed.txt");
        let doc="UNSELECTED_BEFORE\nSelected result 中文\nUNSELECTED_AFTER";fs::write(&file,doc)?;library.add_attachment(&unit,&file)?;
        let m=library.load(&unit)?;let a=m.attachments[0].clone();let q="Selected result 中文";let at=doc.find(q).unwrap();
        let exe=root.join("quick-material-peer");fs::write(&exe,include_str!("../../litshop-research/tests/fixtures/quick_assistant_material_peer.py"))?;
        fs::set_permissions(&exe,fs::Permissions::from_mode(0o700))?;
        let mut p=AgentProfile::new("Controlled native material".into(),exe)?;p.timeout_seconds=10;
        let mut registry=AgentRegistry::load(&registry_path)?;let id=p.id.clone();registry.insert(p)?;registry.set_reader_default(AgentRoleKind::Assistant,Some(&id))?;registry.save(&registry_path)?;
        let panel=Uuid::new_v4();let mut port=NativeQuickAssistantPort::spawn_with_library(panel,ResultGuard::default(),library_root)?;
        fn wait(port:&mut NativeQuickAssistantPort,stage:&str,check:impl Fn(&QuickAssistantSnapshot)->bool)->Result<QuickAssistantSnapshot>{
            let deadline=Instant::now()+Duration::from_secs(18);
            loop{if let Ok(s)=port.snapshot(){if check(&s){return Ok(s);}}ensure!(Instant::now()<deadline,"Native material stage timed out: {stage}");thread::sleep(Duration::from_millis(20));}
        }
        fn action(port:&mut NativeQuickAssistantPort,s:&QuickAssistantSnapshot,stage:&str,action:QuickAssistantAction,expected:QuickAckOutcome)->Result<QuickAssistantSnapshot>{
            let request=Uuid::new_v4();ensure!(port.request(QuickAssistantViewKey{panel:s.panel,revision:s.revision},request,action)==QuickAssistantReceipt::Queued,"Native material request not queued at {stage}");
            let out=wait(port,stage,|s|s.ack.is_some_and(|a|a.request==request))?;assert_eq!(out.ack.unwrap().outcome,expected,"{stage}");Ok(out)
        }
        let idle=wait(&mut port,"idle",|s|s.can_new)?;assert!(!idle.can_material);
        let choices=action(&mut port,&idle,"new",QuickAssistantAction::NewConversation,QuickAckOutcome::Accepted)?;
        let picked=action(&mut port,&choices,"profile",QuickAssistantAction::SelectProfile(choices.profiles[0].id),QuickAckOutcome::Accepted)?;
        action(&mut port,&picked,"launch",QuickAssistantAction::ApproveLaunch(picked.launch_review.as_ref().unwrap().id),QuickAckOutcome::Accepted)?;
        let ready=wait(&mut port,"material eligible actual actor",|s|s.can_material)?;
        let chat=ready.archive.context("Missing actual archive")?.chat;
        let one=action(&mut port,&ready,"at selected unit",QuickAssistantAction::AddLiterature{unit:unit.clone(),revision:m.revision},QuickAckOutcome::Accepted)?;
        let two=action(&mut port,&one,"plus exact excerpt",QuickAssistantAction::AddExcerpt(QuickExcerptSelection::Managed{
            unit,revision:m.revision,attachment:a.id,version:a.version,sha256:a.sha256,range:at..at+q.len(),quote:q.into()
        }),QuickAckOutcome::Accepted)?;
        assert_eq!(two.materials.len(),2);
        assert!(!root.join("material-prompted").exists());
        let bypass=action(&mut port,&two,"ordinary send cannot omit reviewed selection",QuickAssistantAction::Send("Explain selected evidence".into()),QuickAckOutcome::Rejected)?;
        let rejected=action(&mut port,&bypass,"recoverable oversized question",QuickAssistantAction::PrepareMaterial("q".repeat(litshop_research::quick_assistant_materials::MAX_MATERIAL_QUESTION_BYTES+1)),QuickAckOutcome::Rejected)?;
        assert_eq!(rejected.materials,two.materials);
        assert!(rejected.material_review.is_none()&&rejected.can_material&&!root.join("material-prompted").exists());
        assert_eq!(rejected.notice,Some(QuickHostNotice::MaterialQuestionRejected));
        let review=action(&mut port,&rejected,"prepare material review",QuickAssistantAction::PrepareMaterial("Explain selected evidence".into()),QuickAckOutcome::Accepted)?;
        let old=review.material_review.as_ref().context("Missing material review")?.id;
        assert!(!review.can_send&&!review.can_material&&!root.join("material-prompted").exists());
        let cancelled=action(&mut port,&review,"cancel review",QuickAssistantAction::DenyMaterial(old),QuickAckOutcome::Accepted)?;
        assert!(cancelled.material_review.is_none()&&cancelled.materials.len()==2&&!root.join("material-prompted").exists());
        let review=action(&mut port,&cancelled,"fresh review",QuickAssistantAction::PrepareMaterial("Explain selected evidence".into()),QuickAckOutcome::Accepted)?;
        let new=review.material_review.as_ref().context("Missing fresh review")?;
        assert_ne!(new.id,old);let approved_id=new.id;let visible=new.visible.clone();
        assert!(visible.contains(q)&&!visible.contains("UNSELECTED_")&&!visible.contains(root.to_str().unwrap()));
        let stale=action(&mut port,&review,"stale review ID",QuickAssistantAction::ApproveMaterial(old),QuickAckOutcome::Rejected)?;
        action(&mut port,&stale,"explicit material approval",QuickAssistantAction::ApproveMaterial(approved_id),QuickAckOutcome::Accepted)?;
        let done=wait(&mut port,"actual material answer",|s|s.can_send&&s.messages.len()==2)?;
        assert!(done.materials.is_empty()&&done.material_review.is_none());
        assert_eq!(done.messages[0].text,visible);assert_eq!(done.messages[1].text,"Material answer");
        assert_eq!(done.archive.unwrap().chat,chat);
        assert_eq!(fs::read_to_string(root.join("material-prompted"))?,"1\n");
        port.retire(panel,QuickAssistantRetire::ExplicitClose)?;let watch=port.retirement_watch();let deadline=Instant::now()+Duration::from_secs(18);
        while !watch.done.load(Ordering::Acquire){ensure!(Instant::now()<deadline,"Material owner retirement timed out");thread::sleep(Duration::from_millis(20));}
        assert!(!watch.unresolved.load(Ordering::Acquire));Ok(())
    }
    /// Actual isolated profile -> owner review -> real ACP peer -> exact
    /// durable messages -> explicit retirement through this native port.
    /// The parent fixture runs a separate test process with a canonical
    /// private config/HOME/TMPDIR; never writes the device owner's registry.
    #[cfg(target_os="linux")]
    #[test]
    #[ignore="controlled local ACP; requires the compiled native GUI test binary"]
    fn actual_native_quick_assistant_reviewed_two_turns()->Result<()>{
        use std::{fs,process::Command};
        let temp=tempfile::tempdir()?;let root=temp.path().canonicalize()?;
        for folder in ["home","config","tmp"]{fs::create_dir(root.join(folder))?;}
        let child=Command::new(std::env::current_exe()?).env_clear()
            .env("PATH","/usr/bin:/bin").env("HOME",root.join("home")).env("XDG_CONFIG_HOME",root.join("config"))
            .env("TMPDIR",root.join("tmp")).env("LITSHOP_TEST_QUICK_NATIVE_BRIDGE",&root)
            .args(["--exact","quick_assistant_bridge_ui::tests::actual_native_quick_assistant_child","--ignored","--nocapture"])
            .output()?;
        let stdout=String::from_utf8_lossy(&child.stdout);let stderr=String::from_utf8_lossy(&child.stderr);
        ensure!(child.status.success()&&stdout.contains("actual_native_quick_assistant_child ... ok"),"Controlled Quick Assistant child failed: {stdout}\n{stderr}");
        Ok(())
    }
    #[cfg(target_os="linux")]
    #[test]
    #[ignore="only the isolated parent fixture may invoke this worker"]
    fn actual_native_quick_assistant_child()->Result<()>{
        use std::{fs,os::unix::fs::PermissionsExt};
        let root=PathBuf::from(std::env::var_os("LITSHOP_TEST_QUICK_NATIVE_BRIDGE").context("Run isolated parent only")?);
        let registry_path=default_registry_path()?;
        ensure!(root.is_absolute()&&root.canonicalize()?==root
            &&registry_path==root.join("config/litshop/agent-profiles.json")
            &&std::env::var_os("HOME")==Some(root.join("home").into_os_string())
            &&std::env::var_os("TMPDIR")==Some(root.join("tmp").into_os_string())&&!registry_path.exists(),
            "Quick Assistant fixture is not isolated");
        let exe=root.join("quick-native-peer");fs::write(&exe,include_str!("../../litshop-research/tests/fixtures/quick_assistant_pause_reap_peer.py"))?;
        fs::set_permissions(&exe,fs::Permissions::from_mode(0o700))?;
        let mut profile=AgentProfile::new("Controlled native assistant".into(),exe)?;profile.timeout_seconds=10;
        let mut registry=AgentRegistry::load(&registry_path)?;let id=profile.id.clone();registry.insert(profile)?;registry.set_reader_default(AgentRoleKind::Assistant,Some(&id))?;registry.save(&registry_path)?;
        let panel=Uuid::new_v4();let mut port=NativeQuickAssistantPort::spawn(panel,ResultGuard::default())?;
        fn wait(port:&mut NativeQuickAssistantPort,stage:&str,predicate:impl Fn(&QuickAssistantSnapshot)->bool)->Result<QuickAssistantSnapshot>{
            let deadline=Instant::now()+Duration::from_secs(18);
            let mut last="no snapshot".to_owned();
            loop{
                if let Ok(snapshot)=port.snapshot(){
                    if predicate(&snapshot){return Ok(snapshot);}
                    last=format!("phase={:?}, can_send={}, can_pause={}, rows={}, live_bytes={}, incomplete={}, notice={:?}",
                        snapshot.phase,snapshot.can_send,snapshot.can_pause,snapshot.messages.len(),snapshot.active_response.len(),snapshot.live_incomplete,snapshot.notice);
                }
                ensure!(Instant::now()<deadline,"Actual native Quick Assistant projection timed out at {stage}: {last}");
                thread::sleep(Duration::from_millis(20));
            }
        }
        fn request(port:&mut NativeQuickAssistantPort,stage:&str,view:&QuickAssistantSnapshot,action:QuickAssistantAction,expect:QuickAckOutcome)->Result<QuickAssistantSnapshot>{
            let key=QuickAssistantViewKey{panel:view.panel,revision:view.revision};let id=Uuid::new_v4();
            ensure!(port.request(key,id,action)==QuickAssistantReceipt::Queued,"Quick native request not queued at {stage}");
            let next=wait(port,stage,|s|s.ack.is_some_and(|a|a.request==id))?;
            assert_eq!(next.ack.unwrap().outcome,expect,"Unexpected Quick Assistant receipt at {stage}");Ok(next)
        }
        let idle=wait(&mut port,"local idle",|s|s.can_new)?;
        assert!(!root.join("spawned").exists());
        let catalog_path=registry_path.with_file_name("research-chats.sqlite3");
        assert!(!catalog_path.exists());
        let choices=request(&mut port,"selectable profiles",&idle,QuickAssistantAction::NewConversation,QuickAckOutcome::Accepted)?;
        assert_eq!(choices.profiles.len(),1);let choice=choices.profiles[0].id;
        // A stale view key must not prepare or launch even this real peer.
        let rejected=request(&mut port,"stale profile request",&idle,QuickAssistantAction::SelectProfile(choice),QuickAckOutcome::Rejected)?;
        assert!(!catalog_path.exists()&&!root.join("spawned").exists());
        let reviewed=request(&mut port,"actual launch review",&rejected,QuickAssistantAction::SelectProfile(choice),QuickAckOutcome::Accepted)?;
        let review=reviewed.launch_review.as_ref().context("Missing actual launch review")?;
        assert_eq!(review.details.configuration,"Controlled native assistant");
        assert_eq!(review.details.program_name,"quick-native-peer");
        assert_eq!(review.details.program_path,root.join("quick-native-peer").to_str().unwrap());
        assert!(review.details.bounded()&&review.details.arguments.is_empty()&&review.details.environment_refs.is_empty());
        let review=review.id;
        assert!(catalog_path.exists()&&!root.join("spawned").exists());
        request(&mut port,"approved launch admission",&reviewed,QuickAssistantAction::ApproveLaunch(review),QuickAckOutcome::Accepted)?;
        let ready=wait(&mut port,"actual first Ready",|s|s.can_send)?;
        assert_eq!(ready.model_label.as_deref(),Some("fixture-model"));
        assert!(ready.context_used.is_none()&&ready.context_size.is_none());
        let chat=ready.archive.context("Missing durable initial row")?.chat;
        let admitted=request(&mut port,"first send admission",&ready,QuickAssistantAction::Send("pause request".into()),QuickAckOutcome::Accepted)?;
        assert_eq!(admitted.messages.first().map(|m|m.text.as_str()),Some("pause request"));
        // The baseline credential boundary releases only completed tokens.
        // The peer has flushed the full chunk, then waits for actual cancel.
        // Its observed safe prefix proves the worker processed that chunk;
        // the unfinished "answer" token must not be released until terminal.
        let running=wait(&mut port,"actual pause gate and guarded prefix",|s|s.can_pause&&s.active_response=="Deferred pause ")?;
        request(&mut port,"exact pause admission",&running,QuickAssistantAction::Pause,QuickAckOutcome::Accepted)?;
        let idle=wait(&mut port,"same actor cancelled turn retained",|s|s.can_send&&s.messages.len()==2)?;
        assert_eq!(idle.archive.unwrap().chat,chat);
        assert_eq!(idle.messages.last().map(|m|m.text.as_str()),Some("Deferred pause answer"));
        // Replaying the old pause view cannot cancel the next turn.
        let current=request(&mut port,"stale pause refused",&running,QuickAssistantAction::Pause,QuickAckOutcome::Rejected)?;
        request(&mut port,"same actor second admission",&current,QuickAssistantAction::Send("next request".into()),QuickAckOutcome::Accepted)?;
        let ready=wait(&mut port,"second terminal retained",|s|s.can_send&&s.messages.len()==4)?;
        assert_eq!(ready.archive.unwrap().chat,chat);
        assert_eq!(ready.messages.last().map(|m|m.text.as_str()),Some("Normal answer"));
        port.retire(panel,QuickAssistantRetire::ExplicitClose)?;
        let retired=port.retirement_watch();let deadline=Instant::now()+Duration::from_secs(18);
        while !retired.done.load(Ordering::Acquire){ensure!(Instant::now()<deadline,"Quick Assistant actual retirement timed out");thread::sleep(Duration::from_millis(20));}
        assert!(!retired.unresolved.load(Ordering::Acquire));
        let db=litshop_research::agent_chat_catalog::ChatCatalog::open_readonly(&catalog_path)?;
        assert!(db.is_quick_conversation(&chat.to_string())?);
        let row=db.get(&chat.to_string())?.context("Missing durable quick archive")?;
        assert!(row.readonly&&row.project.is_none());
        assert_eq!(row.body.messages,vec![(true,"pause request".into()),(false,"Deferred pause answer".into()),(true,"next request".into()),(false,"Normal answer".into())]);
        assert_eq!(fs::read_to_string(root.join("spawned"))?,"1\n");
        assert_eq!(fs::read_to_string(root.join("prompted"))?,"1\n2\n");
        Ok(())
    }

}
