//! Trusted native research-owner host. Borrow the existing sole StudyStore
//! through StudyRunner; do not open a second writer while children are active.
//! Rust-native authority only. No browser token or server-side bool is an
//! owner action; a native host must bind each review/control to real UI input.
use anyhow::{ensure,Context,Result};
use crate::{delegated_run_policy::{DelegatedRoleSelection,DelegatedRunScopeReview,DelegatedQuestionHandler,DelegatedRunPolicy,DelegatedCandidate,DelegatedAdmissionFence,DelegatedRunScopeStatus},study_project::StudyProject,
    study_scheduler::{StudyStore,MainSessionReview,MainCoordinatorSession,MainWorkflowSelection,CoordinatorProgress,ReclaimRecord},
    task_manual_session::{TaskManualRuntime,TaskManualLaunchReview,ManualSessionView,ManualAction,ManualControlReceipt,ManualReclaimUpdate}};
use litshop_plugins::{acp::{AcpAuthMethod,AcpConnectFailure},acp_sessions::{AgentOptionView,ModelCapacityControl,SessionManager,SessionPhase,SessionStatus,SessionUpdate},
    agent_telemetry::{AccountQuota,ContextBreakdown},execution_result_guard::ResultGuard,
    agent_profiles::{AgentProfile,ConfigValue,default_registry_path},prompt_content::PromptCapabilities};
use std::{collections::VecDeque,time::{Duration,Instant}};
use uuid::Uuid;

pub struct NativeMainLaunchReview{owner:Uuid,nonce:Uuid,review:MainSessionReview}
impl NativeMainLaunchReview{
    pub fn review(&self)->&MainSessionReview{&self.review}
}
#[derive(Clone,Debug,Eq,PartialEq)]
struct MainFence{epoch:String,revision:u64,phase:SessionPhase,active_turn:Option<u64>,completed_turn:Option<u64>,owner_closing:bool,fresh_turn_ready:bool}
/// Owner-only display shape shared by native Coordinator and explicitly
/// opened manual-task actors. The caller proves the exact held actor and
/// scope BEFORE using the reducer; no shared session or launch authority.
/// No profile IDs, remote/session credentials, raw option values, mutation
/// controls, cost estimates, or reference-catalog capacity inference.
#[derive(Clone,Debug,PartialEq)]
pub struct NativeMainTelemetry{
    /// The exact in-memory actor observation; not an action/approval revision.
    pub runtime_revision:u64,
    pub rounds:Option<u64>,
    pub tool_calls:Option<u64>,
    pub config_revision:u64,
    pub config_pending:bool,
    pub model:Option<String>,
    pub effort:Option<String>,
    pub context_tier:Option<String>,
    pub output_tier:Option<String>,
    pub capabilities:Option<PromptCapabilities>,
    pub context:Option<NativeMainContext>,
    pub quota:Option<AccountQuota>,
    pub cache_warning:bool,
    /// Actual completed physical turn's average wall TPS, only if both
    /// recorded configuration revisions still match this actor's current configuration.
    pub average_wall_tps:Option<f64>,
}
#[derive(Clone,Debug,PartialEq)]
pub struct NativeMainContext{
    pub used:u64,pub size:u64,pub breakdown:Option<ContextBreakdown>,
}
impl NativeMainTelemetry{
    fn safe_label(value:&str,guard:&ResultGuard)->Option<String>{
        (!value.is_empty()&&value.len()<=96&&value==value.trim()&&
            value.chars().all(|c|c.is_alphanumeric()||matches!(c,' '|'-'|'_'|'.'|'('|')'|'+'|','|'%'|'·'))&&
            guard.check_bytes(value.as_bytes()).is_ok()).then(||value.to_owned())
    }
    fn primary(option:&AgentOptionView)->Option<u8>{
        if !option.research_control_allowed(){return None;}
        match option.category.as_deref(){
            Some("model")=>Some(0),Some("thought_level")=>Some(1),
            None=>match option.id.chars().filter(|c|c.is_ascii_alphanumeric()).map(|c|c.to_ascii_lowercase()).collect::<String>().as_str(){
                "model"|"modelid"|"modelselection"=>Some(0),
                "thoughtlevel"|"reasoningeffort"|"reasoning"|"reasoninglevel"=>Some(1),
                _=>None,
            },
            _=>None,
        }
    }
    fn selected_label(options:&[AgentOptionView],matches:impl Fn(&AgentOptionView)->bool,allow_raw:impl Fn(&str)->bool,guard:&ResultGuard)->Option<String>{
        let mut found=options.iter().filter(|o|matches(o));
        let first=found.next()?;
        if found.next().is_some(){return None;}
        let ConfigValue::Select(value)=&first.current else{return None};
        let mut labels=first.values.iter().filter(|(v,_)|v==&first.current);
        let (_,label)=labels.next()?;
        if labels.next().is_some()||(label==value&&!allow_raw(value)){return None;}
        Self::safe_label(label,guard)
    }
    fn public_tier(value:&str)->bool{
        let v=value.to_ascii_lowercase();
        let n=v.strip_suffix('k').or_else(||v.strip_suffix('m')).unwrap_or(&v);
        (!n.is_empty()&&n.bytes().all(|b|b.is_ascii_digit()))
            ||matches!(v.as_str(),"small"|"medium"|"large"|"default"|"auto"|"long"|"max"|"high"|"low")
    }
    fn safe_quota(raw:&AccountQuota,guard:&ResultGuard)->Option<AccountQuota>{
        // Preserve actual numeric observations/windows/units; replace
        // opaque IDs (which are not human labels) only in this local
        // presentation DTO. No hidden provider/account IDs are exposed.
        let mut quota=raw.clone();
        for pool in &mut quota.pools{
            pool.pool_id="—".into();
            pool.label=pool.label.as_deref().and_then(|v|Self::safe_label(v,guard));
            for meter in &mut pool.meters{
                meter.meter_id="—".into();
                meter.label=meter.label.as_deref().and_then(|v|Self::safe_label(v,guard));
                meter.unit=meter.unit.as_deref().and_then(|v|Self::safe_label(v,guard));
                meter.window=meter.window.as_deref().and_then(|v|Self::safe_label(v,guard));
                meter.resets_at=meter.resets_at.take().filter(|v|v.len()<=48&&v.bytes().all(|b|b.is_ascii_digit()||matches!(b,b'T'|b'Z'|b':'|b'-'|b'+'|b'.'))&&guard.check_bytes(v.as_bytes()).is_ok());
            }
        }
        guard.check_json(&serde_json::to_value(&quota).ok()?).ok()?;
        Some(quota)
    }
    fn completed_wall_tps(status:&SessionStatus,guard:&ResultGuard)->Option<f64>{
        use litshop_plugins::turn_telemetry::{TokenBasis,TurnOutcome};
        if status.active_turn.is_some()||status.config_pending||status.config_revision==0||status.telemetry_persist_failed{return None;}
        let receipt=status.last_turn_telemetry.as_deref()?;
        if receipt.local_session_id!=status.local_id||receipt.session_epoch.as_deref()!=Some(status.session_epoch.as_str())
            ||status.completed_turn!=Some(receipt.turn)||receipt.turn==0||receipt.profile_id!=status.binding.profile_id
            ||receipt.profile_revision!=status.binding.profile_revision||receipt.executable_sha256!=status.binding.executable_sha256
            ||receipt.config_before.revision!=status.config_revision||receipt.config_after.revision!=status.config_revision
            ||receipt.outcome!=TurnOutcome::Completed||receipt.statistics.elapsed_ms==0
            ||!matches!(receipt.statistics.token_basis,TokenBasis::ProviderTurn|TokenBasis::ObservedModelCalls){return None;}
        let rate=receipt.statistics.average_tps.filter(|v|v.is_finite()&&*v>=0.)?;
        guard.check_json(&serde_json::json!(rate)).ok()?;
        Some(rate)
    }
    /// A caller must prove the exact current actor and launch binding first.
    /// This reducer only produces the sanitized display DTO; it grants no action.
    pub fn from_status(profile:&AgentProfile,status:&SessionStatus,guard:&ResultGuard)->Option<Self>{
        if !matches!(status.phase,SessionPhase::Ready|SessionPhase::Running)||status.binding.profile_id!=profile.id
            ||status.binding.profile_revision!=profile.revision{return None;}
        let caps=status.negotiated.as_ref()?;
        let mut view=Self{runtime_revision:status.runtime_revision,rounds:status.started_turn_count,tool_calls:status.cumulative_tool_calls,
            config_revision:status.config_revision,config_pending:status.config_pending,
            model:None,effort:None,context_tier:None,output_tier:None,capabilities:None,context:None,quota:None,cache_warning:false,average_wall_tps:None};
        if status.config_pending{return Some(view);}
        // Use the existing actual-current model resolver first: it denies
        // conflicting modern/legacy values, stale or opaque model IDs. A
        // matching negotiated human label is display only, never a raw ID.
        let actual=litshop_plugins::agent_settings_projection::model_overview(profile,Some(status)).and_then(|v|v.model);
        view.model=actual.as_deref().and_then(|actual|{
            Self::selected_label(&caps.options,|o|Self::primary(o)==Some(0)&&o.current==ConfigValue::Select(actual.to_owned()),
                litshop_plugins::agent_settings_projection::public_model_label,guard)
                .or_else(||Self::safe_label(actual,guard))
        });
        view.effort=Self::selected_label(&caps.options,|o|Self::primary(o)==Some(1),litshop_plugins::agent_settings_projection::public_thinking_label,guard);
        view.context_tier=Self::selected_label(&caps.options,|o|o.model_capacity_control()==Some(ModelCapacityControl::ContextWindow),Self::public_tier,guard);
        view.output_tier=Self::selected_label(&caps.options,|o|o.model_capacity_control()==Some(ModelCapacityControl::MaxOutput),Self::public_tier,guard);
        view.capabilities=Some(caps.prompt_capabilities);
        view.context=status.usage.context.as_ref().filter(|usage|usage.size>0).and_then(|usage|{
            let context=NativeMainContext{used:usage.used,size:usage.size,breakdown:usage.breakdown.clone()};
            guard.check_json(&serde_json::json!({"used":context.used,"size":context.size,"breakdown":context.breakdown})).ok()?;
            Some(context)
        });
        if !status.quota_pending&&status.supports_account_quota{
            view.quota=status.usage.account_quota.as_ref().and_then(|q|Self::safe_quota(q,guard));
        }
        view.cache_warning=status.cache_reuse_warning_revision.is_some();
        view.average_wall_tps=Self::completed_wall_tps(status,guard);
        Some(view)
    }
}
pub struct NativeMainView{
    owner:Uuid,nonce:Uuid,fence:MainFence,
    pub progress:CoordinatorProgress,pub epoch:String,pub phase:SessionPhase,
    pub active_turn:Option<u64>,pub completed_turn:Option<u64>,
    pub connection_failure:Option<AcpConnectFailure>,
    pub telemetry:Option<NativeMainTelemetry>,
}
impl NativeMainView{
    fn admitted(&self)->bool{self.progress.phase==crate::study_scheduler::CoordinatorPhase::RecordedActive
        &&self.progress.actor.as_ref().is_some_and(|a|a.session_epoch==self.epoch)}
    pub fn can_send(&self)->bool{!self.fence.owner_closing&&self.fence.fresh_turn_ready&&self.admitted()&&self.phase==SessionPhase::Ready&&self.active_turn.is_none()}
    pub fn can_cancel(&self)->bool{!self.fence.owner_closing&&self.admitted()&&self.phase==SessionPhase::Running&&self.active_turn.is_some()}
    pub fn can_close(&self)->bool{!self.fence.owner_closing&&matches!(self.phase,SessionPhase::Ready|SessionPhase::Running|SessionPhase::Opening)}
}
pub enum NativeMainAction{Send(String),Cancel,Close}
#[derive(Clone,Debug,PartialEq,Eq)]
pub enum NativeResearchNotice{
    Reclaim(ManualReclaimUpdate),
    /// Generic safe notification; don't surface raw paths or peer errors.
    ReclaimUnavailable,
    ManualUnavailable,
    CoordinatorUnavailable,
    CoordinatorAuthenticationRequired{failure:AcpConnectFailure},
    /// Actual workers reaped, but terminal scheduler journal could not be
    /// observed/committed. Next owner open performs ordinary recovery.
    ResearchRecoveryRequired,
    DelegatedRunStarted{task_id:String,run_id:String},
    DelegatedRunUnavailable{task_id:Option<String>},
}
pub(crate) struct NativeResearchOwnerRuntime{
    id:Uuid,project:StudyProject,guard:ResultGuard,
    coordinator_sessions:SessionManager,coordinator:Option<MainCoordinatorSession>,
    manual:TaskManualRuntime,launch_review:Option<Uuid>,main_view:Option<Uuid>,
    delegation_enabled:bool,delegated_review:Option<Uuid>,delegated_scope:Option<DelegatedRunPolicy>,
    notices:VecDeque<NativeResearchNotice>,main_updates:VecDeque<SessionUpdate>,
    last_coordinator_failure:Option<AcpConnectFailure>,closing:bool,
}
impl NativeResearchOwnerRuntime{
    pub(crate) fn new(project:&StudyProject,store:&StudyStore,guard:ResultGuard)->Result<Self>{
        ensure!(store.root()==project.root().join("schedule"),"Native research owner needs exact sole scheduler");
        project.revalidate()?;
        let mut coordinator_sessions=SessionManager::new();coordinator_sessions.set_result_guard(guard.clone())?;
        Ok(Self{id:Uuid::new_v4(),project:project.clone(),guard:guard.clone(),coordinator_sessions,
            coordinator:None,manual:TaskManualRuntime::new(project,guard)?,launch_review:None,main_view:None,delegation_enabled:false,delegated_review:None,delegated_scope:None,notices:VecDeque::new(),main_updates:VecDeque::new(),last_coordinator_failure:None,closing:false})
    }
    /// Native scheduler resident-verifier lane borrows this same actual
    /// main Coordinator actor. Never expose its SessionManager to the model
    /// or construct a second Coordinator to service bibliographic work.
    pub(crate) fn coordinator_sessions(&self)->&SessionManager{&self.coordinator_sessions}
    pub(crate) fn composer_capabilities(&self,project:&str,generation:u64,id:&str,epoch:&str)->Option<Vec<crate::lazy_capabilities::ComposerCapability>>{
        self.coordinator.as_ref()?.composer_capabilities(&self.coordinator_sessions,project,generation,id,epoch)
    }
    pub(crate) fn check(&self,project:&StudyProject,store:&StudyStore)->Result<()>{
        self.project.revalidate()?;project.revalidate()?;
        ensure!(self.project.root()==project.root()&&self.project.try_snapshot()?.id==project.try_snapshot()?.id&&store.root()==self.project.root().join("schedule"),
            "Native research owner scope changed");Ok(())
    }
    fn notify(&mut self,notice:NativeResearchNotice){
        if self.notices.len()==128{self.notices.pop_front();}
        self.notices.push_back(notice);
    }
    pub(crate) fn reclaim_task_id(&self)->Option<&str>{self.manual.reclaim_task_id()}
    pub(crate) fn reclaim_available(&self)->bool{self.coordinator.as_ref().is_some_and(|c|c.live_reclaim_actor(&self.coordinator_sessions).is_ok())&&self.manual.reclaim_available()}
    pub(crate) fn manual_live(&self)->bool{self.manual.live()}
    pub(crate) fn coordinator_live(&self)->bool{self.coordinator.is_some()||self.coordinator_sessions.owned_worker_count()!=0}
    pub(crate) fn notices(&mut self)->Vec<NativeResearchNotice>{self.notices.drain(..).collect()}
    pub(crate) fn prepare_main(&mut self,store:&StudyStore,binding_id:&str,selection:MainWorkflowSelection)->Result<NativeMainLaunchReview>{
        self.launch_review=None;
        ensure!(!self.closing&&self.coordinator.is_none()&&self.coordinator_sessions.owned_worker_count()==0,"Coordinator still open or not reaped");
        let snapshot=self.project.try_snapshot()?;
        let review=MainSessionReview::prepare_guarded(store,&self.project,&snapshot,&default_registry_path()?,binding_id,selection,&self.guard)?;
        let nonce=Uuid::new_v4();self.launch_review=Some(nonce);
        Ok(NativeMainLaunchReview{owner:self.id,nonce,review})
    }
    pub(crate) fn start_main(&mut self,store:&mut StudyStore,review:NativeMainLaunchReview,approved:bool)->Result<()>{
        let exact=self.launch_review.take();
        ensure!(approved&&review.owner==self.id&&exact==Some(review.nonce)&&!self.closing&&self.coordinator.is_none()
            &&self.coordinator_sessions.owned_worker_count()==0,"Exact native Coordinator launch approval required; prior worker must be reaped");
        self.main_view=None;self.main_updates.clear();self.last_coordinator_failure=None;
        self.delegated_review=None;self.delegated_scope=None;
        self.delegation_enabled=review.review.tools().iter().any(|t|t["name"]==litshop_plugins::todo_wire::DELEGATE);
        self.coordinator=Some(MainCoordinatorSession::start(store,&mut self.coordinator_sessions,review.review,true)?);
        Ok(())
    }
    fn project_main(&self,store:&StudyStore,nonce:Uuid)->Result<NativeMainView>{
        let c=self.coordinator.as_ref().context("No current Coordinator")?;
        let status=c.status(&self.coordinator_sessions).context("Coordinator actor unavailable")?;
        let progress=store.coordinator_progress()?.context("Coordinator journal unavailable")?;
        ensure!(progress.conversation_id==c.id()&&progress.actor.as_ref().is_none_or(|a|a.session_epoch==status.session_epoch),"Coordinator epoch changed");
        let fence=MainFence{epoch:status.session_epoch.clone(),revision:progress.revision,phase:status.phase,
            active_turn:status.active_turn,completed_turn:status.completed_turn,owner_closing:self.closing||c.closing(),fresh_turn_ready:c.fresh_turn_ready(&self.coordinator_sessions,false)};
        let telemetry=(!fence.owner_closing).then(||c.composer_telemetry(&self.coordinator_sessions,&status,&progress,&self.guard)).flatten();
        Ok(NativeMainView{owner:self.id,nonce,fence,progress,epoch:status.session_epoch,phase:status.phase,active_turn:status.active_turn,completed_turn:status.completed_turn,connection_failure:status.connection_failure,telemetry})
    }
    pub(crate) fn coordinator_failure(&self)->Option<AcpConnectFailure>{
        self.coordinator.as_ref().and_then(|c|self.coordinator_sessions.try_observed_status(c.id()).and_then(|s|s.connection_failure)
            .or_else(||c.connection_failure())).or(self.last_coordinator_failure)
    }
    fn observe_coordinator_failure(&mut self){
        let observed=self.coordinator.as_ref().and_then(|c|self.coordinator_sessions.try_observed_status(c.id()).and_then(|s|s.connection_failure)
            .or_else(||c.connection_failure()));
        if let Some(failure)=observed.filter(|f|Some(*f)!=self.last_coordinator_failure){
            self.last_coordinator_failure=Some(failure);
            if matches!(failure,AcpConnectFailure::AuthenticationRequired|AcpConnectFailure::AuthenticationUnavailable|
                AcpConnectFailure::AuthenticationDeclined|AcpConnectFailure::AuthenticationFailed){
                self.notify(NativeResearchNotice::CoordinatorAuthenticationRequired{failure});
            }
        }
    }
    pub(crate) fn main_status(&mut self,store:&StudyStore)->Result<Option<NativeMainView>>{
        self.main_view=None;
        if self.coordinator.is_none(){return Ok(None)}
        let nonce=Uuid::new_v4();let view=self.project_main(store,nonce)?;self.main_view=Some(nonce);Ok(Some(view))
    }
    pub(crate) fn main_control(&mut self,store:&StudyStore,view:NativeMainView,action:NativeMainAction,approved:bool)->Result<Option<u64>>{
        let expected=self.main_view.take();
        ensure!(approved&&view.owner==self.id&&expected==Some(view.nonce),"Exact native Coordinator action required");
        let current=self.project_main(store,view.nonce)?;
        ensure!(view.fence==current.fence,"Coordinator view changed");
        let coordinator=self.coordinator.as_mut().context("Coordinator unavailable")?;
        match action{
            NativeMainAction::Send(raw) if current.can_send()=>{
                ensure!(!raw.trim().is_empty()&&raw.len()<=512*1024,"Invalid Coordinator prompt");
                let text=self.guard.project_prompt(&raw)?;
                coordinator.refresh_peer_environment(store,&self.coordinator_sessions)?;
                Ok(Some(coordinator.send(&self.coordinator_sessions,text,true)?))
            },
            NativeMainAction::Cancel if current.can_cancel()=>{
                self.coordinator_sessions.cancel(coordinator.id(),current.active_turn.context("No actual turn")?)?;Ok(None)
            },
            NativeMainAction::Close if current.can_close()=>{coordinator.revoke_for_host_shutdown();self.coordinator_sessions.request_owned_workers_close();Ok(None)},
            _=>anyhow::bail!("Coordinator action unavailable")
        }
    }
    pub(crate) fn main_updates(&mut self)->Result<Vec<SessionUpdate>>{
        let mut updates:Vec<_>=self.main_updates.drain(..).collect();
        if let Some(c)=&self.coordinator{updates.extend(self.coordinator_sessions.drain_updates(c.id())?);}
        Ok(updates)
    }
    pub(crate) fn prepare_delegated_scope(&mut self,selected:Vec<DelegatedRoleSelection>,
        max_parallel:usize,runner_limit:usize)->Result<DelegatedRunScopeReview>{
        self.prepare_delegated_scope_with_reads(selected,vec![],max_parallel,runner_limit)
    }
    pub(crate) fn prepare_delegated_scope_with_reads(&mut self,selected:Vec<DelegatedRoleSelection>,
        reads:Vec<crate::delegated_run_policy::DelegatedRoleReadSelection>,max_parallel:usize,runner_limit:usize)->Result<DelegatedRunScopeReview>{
        self.delegated_review=None;
        ensure!(!self.closing&&self.delegation_enabled,"Coordinator delegation capability not selected or owner closing");
        let actor=self.coordinator.as_ref().context("Actual Coordinator unavailable")?.live_delegation_actor(&self.coordinator_sessions)?;
        let nonce=Uuid::new_v4();
        let review=DelegatedRunScopeReview::prepare(self.id,nonce,&self.project,actor,&default_registry_path()?,selected,reads,max_parallel,runner_limit)?;
        self.delegated_review=Some(nonce);Ok(review)
    }
    pub(crate) fn approve_delegated_scope(&mut self,review:DelegatedRunScopeReview,approved:bool,
        questions:Option<DelegatedQuestionHandler>)->Result<()>{
        let nonce=self.delegated_review.take().context("No exact group run review")?;
        let actor=self.coordinator.as_ref().context("Actual Coordinator unavailable")?.live_delegation_actor(&self.coordinator_sessions)?;
        let scope=review.approve(&actor,self.id,nonce,approved,questions)?;
        self.delegated_scope=Some(scope);Ok(())
    }
    pub(crate) fn revoke_delegated_scope(&mut self){self.delegated_review=None;self.delegated_scope=None;}
    pub(crate) fn next_delegated_candidate(&mut self,store:&StudyStore,active:usize,runner_limit:usize)->Result<Option<DelegatedCandidate>>{
        let Some(scope)=self.delegated_scope.as_mut()else{return Ok(None)};
        let actor=match self.coordinator.as_ref().context("Actual Coordinator unavailable")
            .and_then(|c|c.live_delegation_actor(&self.coordinator_sessions)){
            Ok(a)=>a,Err(_)=>{self.revoke_delegated_scope();self.notify(NativeResearchNotice::DelegatedRunUnavailable{task_id:None});return Ok(None)}
        };
        let progress=store.coordinator_progress()?.context("Coordinator journal unavailable")?;
        let schedule=store.snapshot()?;
        match scope.next(&actor,&progress,&schedule,store,active,runner_limit){
            Ok(candidate)=>Ok(candidate),
            Err(_)=>{self.revoke_delegated_scope();self.notify(NativeResearchNotice::DelegatedRunUnavailable{task_id:None});Ok(None)}
        }
    }
    pub(crate) fn delegated_status(&mut self,runner_limit:usize)->Option<DelegatedRunScopeStatus>{
        // A read-only projection during the initial owner review must not
        // consume its one-use nonce just because no policy is approved yet.
        self.delegated_scope.as_ref()?;
        let result=self.delegated_scope.as_ref().and_then(|scope|
            self.coordinator.as_ref().and_then(|c|c.live_delegation_actor(&self.coordinator_sessions).ok())
                .and_then(|actor|scope.status(&actor,runner_limit).ok()));
        if result.is_none(){self.revoke_delegated_scope();}
        result
    }
    pub(crate) fn delegated_admission_current(&self,fence:&DelegatedAdmissionFence)->bool{
        self.delegated_scope.as_ref().zip(self.coordinator.as_ref()).is_some_and(|(scope,c)|
            c.live_delegation_actor(&self.coordinator_sessions).is_ok_and(|actor|scope.admission_current(&actor,fence)))
    }
    pub(crate) fn delegated_notice(&mut self,task_id:String,run_id:Option<String>){
        self.notify(match run_id{Some(run_id)=>NativeResearchNotice::DelegatedRunStarted{task_id,run_id},
            None=>NativeResearchNotice::DelegatedRunUnavailable{task_id:Some(task_id)}});
    }
    pub(crate) fn prepare_manual(&mut self,task:&str,rev:u64,profile:&str,profile_rev:u64)->Result<TaskManualLaunchReview>{
        ensure!(!self.closing,"Native research owner closing");
        self.manual.prepare(task,rev,profile,profile_rev)
    }
    pub(crate) fn start_manual(&mut self,review:TaskManualLaunchReview,approved:bool,
        auth:impl FnOnce(&[AcpAuthMethod])->Option<String>+Send+'static)->Result<String>{
        ensure!(!self.closing,"Native research owner closing");self.manual.start(review,approved,auth)
    }
    pub(crate) fn manual_status(&mut self)->Result<ManualSessionView>{self.manual.status()}
    pub(crate) fn manual_control(&mut self,view:ManualSessionView,action:ManualAction,approved:bool)->Result<ManualControlReceipt>{self.manual.control(view,action,approved)}
    pub(crate) fn request_reclaim(&mut self,store:&mut StudyStore,view:ManualSessionView,reason:String,approved:bool)->Result<ReclaimRecord>{
        let coordinator=self.coordinator.as_ref().context("Actual Coordinator unavailable")?;
        self.manual.request_reclaim(view,store,coordinator,&self.coordinator_sessions,reason,approved)
    }
    /// Native host ticks this alongside scheduled children on the sole
    /// writer. No long waits, no extra approval for Coordinator tool decision.
    pub(crate) fn poll(&mut self,store:&mut StudyStore)->Result<bool>{
        let mut changed=false;
        self.observe_coordinator_failure();
        // A failed launch before an actor receipt may leave an actual worker.
        // This does not authorize another launch or a fake coordinator.
        if self.coordinator.is_none()&&self.coordinator_sessions.owned_worker_count()!=0{
            self.coordinator_sessions.request_owned_workers_close();
            changed|=self.coordinator_sessions.reap_returned_owned_workers()>0;
        }
        if let Some(c)=self.coordinator.as_mut(){
            // Drain before a terminal actor is reaped/forgotten, preserve the
            // bounded live UI events. Durable full history remains the ACP
            // transcript archive, never reconstructed from this preview.
            for update in self.coordinator_sessions.drain_updates(c.id())?{
                if self.main_updates.len()==128{self.main_updates.pop_front();}
                self.main_updates.push_back(update);changed=true;
            }
            match c.poll(store,&mut self.coordinator_sessions){
                Ok(v)=>changed|=v,
                Err(error)=>{
                    c.revoke_for_host_shutdown();self.coordinator_sessions.request_owned_workers_close();
                    return Err(error.context("Coordinator observation unavailable; reap before reopening"));
                }
            }
        }
        self.observe_coordinator_failure();
        if self.coordinator.as_ref().is_some_and(MainCoordinatorSession::finished){
            self.coordinator=None;self.main_view=None;self.revoke_delegated_scope();changed=true;
        }
        if self.manual.live(){
            if self.manual.tick().is_err(){self.manual.force_reap_tick();self.notify(NativeResearchNotice::ManualUnavailable);changed=true;}
            else if let Some(c)=&self.coordinator{
                match self.manual.poll_reclaim(store,c,&self.coordinator_sessions){
                    Ok(Some(update))=>{self.notify(NativeResearchNotice::Reclaim(update));changed=true;},
                    Ok(None)=>{},
                    Err(error)=>{
                        if store.snapshot().is_err(){return Err(error)}
                        self.notify(NativeResearchNotice::ReclaimUnavailable);changed=true;
                    }
                }
            }
        }
        Ok(changed)
    }
    pub(crate) fn live(&self)->bool{self.coordinator.is_some()||self.coordinator_sessions.owned_worker_count()!=0||self.manual.live()}
    pub(crate) fn request_close(&mut self)->Result<()>{
        self.closing=true;self.launch_review=None;self.main_view=None;self.revoke_delegated_scope();
        let result=self.manual.request_close();
        if let Some(c)=&mut self.coordinator{c.revoke_for_host_shutdown();}
        self.coordinator_sessions.request_owned_workers_close();
        result
    }
    /// Fault-only path, not a scheduler operation. Cancel and join returned
    /// workers without opening the journal or synthesizing terminal status.
    /// A later StudyStore reopen recovers recorded abandoned attempts.
    pub(crate) fn force_reap_tick(&mut self)->bool{
        let _=self.request_close();self.observe_coordinator_failure();
        let mut changed=self.manual.force_reap_tick();
        changed|=self.coordinator_sessions.reap_returned_owned_workers()>0;
        if self.coordinator_sessions.owned_worker_count()==0&&self.coordinator.take().is_some(){
            self.main_view=None;changed=true;
            self.notify(NativeResearchNotice::ResearchRecoveryRequired);
        }
        changed
    }
    /// Background reaper owns the sole StudyStore throughout. Grace timeout
    /// is a switch to cancellation/join-only cleanup, NOT permission to
    /// release a live worker or journal lease. Return only after all owned
    /// worker handles actually returned and were joined.
    pub(crate) fn shutdown(&mut self,store:&mut StudyStore)->Result<()>{self.shutdown_with_grace(store,Duration::from_secs(10))}
    pub(crate) fn shutdown_with_grace(&mut self,store:&mut StudyStore,grace:Duration)->Result<()>{
        let mut recovery=self.request_close().is_err();
        let deadline=Instant::now()+grace;
        while self.live(){
            if recovery||Instant::now()>=deadline{
                recovery=true;self.force_reap_tick();
            }else{
                let result=std::panic::catch_unwind(std::panic::AssertUnwindSafe(||self.poll(store)));
                if !matches!(result,Ok(Ok(_))){recovery=true;}
            }
            if self.live(){std::thread::sleep(Duration::from_millis(20));}
        }
        ensure!(!recovery,"Native research workers reaped; journal terminal outcome needs recovery");
        Ok(())
    }
}
