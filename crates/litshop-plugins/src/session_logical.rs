//! SessionManager-owned state for one reviewed logical input. No GUI callback
//! may fabricate a provider terminal or turn a pending XML result into a grant.
use super::*;
use crate::agent_loop::{payload_sha256,LoopBinding,LoopMachine,LoopPolicy,LoopProtocol,LoopTerminal,ReviewToken,StartOrigin};
use std::{collections::BTreeSet,time::Instant};

/// Monotonic absolute lifetime for the controlled interactive fixture.
/// The test may advance its clock to the deadline once, not turn it back
/// or change the deadline. Normal fixture time is the actual Instant clock.
#[cfg(any(test,feature="interactive-test-lane"))]
#[derive(Clone)]
pub(super) struct FixtureLifetime{
    deadline:Instant,advanced:Arc<std::sync::atomic::AtomicBool>,
}
#[cfg(any(test,feature="interactive-test-lane"))]
impl FixtureLifetime{
    fn new(max_lifetime:std::time::Duration)->Result<Self>{
        Ok(Self{deadline:Instant::now().checked_add(max_lifetime).context("Invalid fixture lifetime")?,
            advanced:Arc::new(std::sync::atomic::AtomicBool::new(false))})
    }
    pub(super) fn deadline(&self)->Instant{self.deadline}
    fn now(&self)->Instant{
        let now=Instant::now();
        if self.advanced.load(std::sync::atomic::Ordering::Acquire){now.max(self.deadline)}else{now}
    }
    pub(super) fn live(&self)->bool{self.now()<self.deadline}
    pub(super) fn advance_to_deadline(&self){self.advanced.store(true,std::sync::atomic::Ordering::Release);}
}

pub(super) struct SessionLoop {
    pub(super) boundary:Option<u64>,
    protocol:LoopProtocol,
    task_attempt:Option<crate::agent_loop::TaskAttemptBinding>,
    independent_workspace_id:Option<String>,
    catalog:Option<(BTreeSet<String>,bool)>,
    live:Option<Arc<dyn Fn()->bool+Send+Sync>>,
    machine:Option<LoopMachine>,
    provider:Option<(u64,LoopPermit)>,
    review:Option<(ReviewToken,XmlToolCall)>,
    disclosure:Option<(ReviewToken,String)>,
    receipt:Option<LoopTerminal>,
    awaiting_worker:bool,
    #[cfg(any(test,feature="interactive-test-lane"))] fixture_lifetime:Option<FixtureLifetime>,
    #[cfg(any(test,feature="interactive-test-lane"))] fixture_reservation:Option<(String,String)>, // request, next logical id
    #[cfg(any(test,feature="interactive-test-lane"))] fixture_dispatch:Option<String>,
    // Bounded retired request/logical identities; a cancelled prepared
    // message cannot later be reserved with its old nonce.
    #[cfg(any(test,feature="interactive-test-lane"))] fixture_retired_ids:BTreeSet<String>,
    #[cfg(feature="interactive-test-lane")] controlled_fixture:bool,
}
impl SessionLoop {
    pub(super) fn new(catalog:Option<(BTreeSet<String>,bool)>,native:Option<BTreeSet<String>>,task_attempt:Option<crate::agent_loop::TaskAttemptBinding>,independent_workspace_id:Option<String>,live:Option<Arc<dyn Fn()->bool+Send+Sync>>)->Self{
        let protocol=if native.is_some(){LoopProtocol::Native}else{LoopProtocol::Xml};
        let catalog=native.map(|n|{let required=n.contains("complete");(n,required)}).or(catalog);
        Self{boundary:None,protocol,task_attempt,independent_workspace_id,catalog,live,machine:None,provider:None,review:None,disclosure:None,receipt:None,awaiting_worker:false,
            #[cfg(any(test,feature="interactive-test-lane"))] fixture_lifetime:None,
            #[cfg(any(test,feature="interactive-test-lane"))] fixture_reservation:None,
            #[cfg(any(test,feature="interactive-test-lane"))] fixture_dispatch:None,
            #[cfg(any(test,feature="interactive-test-lane"))] fixture_retired_ids:BTreeSet::new(),
            #[cfg(feature="interactive-test-lane")] controlled_fixture:false}
    }
    #[cfg(any(test,feature="interactive-test-lane"))]
    pub(super) fn enable_interactive_fixture(&mut self,max_lifetime:std::time::Duration)->Result<()>{
        ensure!(self.fixture_lifetime.is_none()&&self.machine.is_none()&&self.task_attempt.is_some()
            &&self.independent_workspace_id.is_none()&&self.catalog.as_ref().is_some_and(|(names,required)|*required&&names.contains("complete"))
            &&!max_lifetime.is_zero()&&max_lifetime<=std::time::Duration::from_secs(24*3600),
            "Fixture requires reviewed task-bound catalogue and finite attempt lifetime");
        // One monotonic absolute deadline for this entire fixture actor,
        // including parked owner input. Never renew on physical/XML or
        // logical turns. Expiry still leaves the mode (and worker) owned.
        self.fixture_lifetime=Some(FixtureLifetime::new(max_lifetime)?);Ok(())
    }
    #[cfg(feature="interactive-test-lane")]
    pub(super) fn enable_controlled_interactive_fixture(&mut self,lifetime:std::time::Duration)->Result<()>{
        self.enable_interactive_fixture(lifetime)?;self.controlled_fixture=true;Ok(())
    }
    #[cfg(any(test,feature="interactive-test-lane"))]
    pub(super) fn fixture_interactive(&self)->bool{self.fixture_lifetime.is_some()}
    #[cfg(any(test,feature="interactive-test-lane"))]
    pub(super) fn fixture_lifetime(&self)->Option<FixtureLifetime>{self.fixture_lifetime.clone()}
    #[cfg(any(test,feature="interactive-test-lane"))]
    pub(super) fn fixture_deadline(&self)->Option<Instant>{self.fixture_lifetime.as_ref().map(FixtureLifetime::deadline)}
    #[cfg(any(test,feature="interactive-test-lane"))]
    pub(super) fn fixture_machine_deadline(&self)->Option<Instant>{self.machine.as_ref().map(LoopMachine::fixture_absolute_deadline)}
    #[cfg(any(test,feature="interactive-test-lane"))]
    pub(super) fn fixture_task_binding(&self)->Option<crate::agent_loop::TaskAttemptBinding>{self.task_attempt.clone()}
    #[cfg(feature="interactive-test-lane")]
    pub(super) fn fixture_loop_binding(&self)->Option<LoopBinding>{self.machine.as_ref().map(|machine|machine.binding().clone())}
    #[cfg(feature="interactive-test-lane")]
    pub(super) fn fixture_terminal(&self)->Option<LoopTerminal>{self.machine.as_ref()?.terminal().cloned()}

    #[cfg(any(test,feature="interactive-test-lane"))]
    pub(super) fn fixture_ready(&self)->Option<LoopTerminal>{
        let terminal=self.fixture_ready_shape()?;
        self.authorized().then_some(terminal)
    }
    /// Structural lock-local snapshot only: the controlled host observer
    /// checks the same cloned session authority outside the State mutex.
    /// The existing actual send gate still checks its own authority.
    #[cfg(any(test,feature="interactive-test-lane"))]
    pub(super) fn fixture_ready_shape(&self)->Option<LoopTerminal>{
        if self.fixture_lifetime.as_ref().is_none_or(|lifetime|!lifetime.live())||self.awaiting_worker||self.provider.is_some()||self.review.is_some()||self.disclosure.is_some(){return None}
        self.machine.as_ref()?.terminal().filter(|t|t.reason==crate::agent_loop::TerminalReason::AwaitingOwnerInput
            &&t.provider_end_turn_verified&&t.lifecycle_report.is_none()).cloned()
    }
    #[cfg(any(test,feature="interactive-test-lane"))]
    pub(super) fn reserve_fixture(&mut self,request:String,logical:String)->Result<()>{
        ensure!(self.fixture_ready().is_some()&&self.fixture_reservation.is_none()&&self.fixture_dispatch.is_none(),"Fixture Ready window already reserved or unavailable");
        self.reserve_fresh_fixture_ids(request,logical)
    }
    /// Called only by the cross-crate controlled host after validating its
    /// exact captured session authority without the State lock. This reserves
    /// a window, never dispatches or changes the existing actual send gates.
    #[cfg(feature="interactive-test-lane")]
    pub(super) fn reserve_fixture_shape(&mut self,request:String,logical:String)->Result<()>{
        ensure!(self.fixture_ready_shape().is_some()&&self.fixture_reservation_available(),"Fixture Ready window already reserved or unavailable");
        self.reserve_fresh_fixture_ids(request,logical)
    }
    #[cfg(any(test,feature="interactive-test-lane"))]
    fn reserve_fresh_fixture_ids(&mut self,request:String,logical:String)->Result<()>{
        ensure!(request!=logical&&self.fixture_retired_ids.len()<=62
            &&!self.fixture_retired_ids.contains(&request)&&!self.fixture_retired_ids.contains(&logical),
            "Retired or exhausted fixture request identity");
        self.fixture_reservation=Some((request,logical));Ok(())
    }
    /// Only the exact host-owned, never-dispatched prepared message may
    /// abandon its reservation. This does not reset the original deadline,
    /// logical budget, Ready witness, or consumed dispatch marker.
    #[cfg(feature="interactive-test-lane")]
    pub(super) fn abandon_fixture_shape(&mut self,request:&str,logical:&str)->Result<()>{
        ensure!(self.fixture_ready_shape().is_some()&&self.fixture_reserved(request,logical)
            &&self.fixture_dispatch.is_none()&&self.fixture_retired_ids.len()<=62,
            "Exact pre-intent fixture reservation unavailable");
        let (request,logical)=self.fixture_reservation.take().expect("Exact pre-intent reservation");
        self.fixture_retired_ids.insert(request);self.fixture_retired_ids.insert(logical);
        Ok(())
    }
    #[cfg(any(test,feature="interactive-test-lane"))]
    pub(super) fn fixture_reservation_available(&self)->bool{
        self.fixture_reservation.is_none()&&self.fixture_dispatch.is_none()
    }
    #[cfg(any(test,feature="interactive-test-lane"))]
    pub(super) fn fixture_reserved(&self,request:&str,logical:&str)->bool{
        self.fixture_reservation.as_ref().is_some_and(|(r,l)|r==request&&l==logical)
    }
    #[cfg(any(test,feature="interactive-test-lane"))]
    pub(super) fn consume_fixture(&mut self,request:&str,logical:&str)->Result<()>{
        ensure!(self.fixture_ready().is_some()&&self.fixture_reserved(request,logical)&&self.fixture_dispatch.is_none(),"Stale fixture intent");
        self.fixture_reservation.take();self.fixture_dispatch=Some(logical.into());Ok(())
    }
    #[cfg(any(test,feature="interactive-test-lane"))]
    pub(super) fn fixture_logical_is(&self,logical:&str)->bool{
        self.machine.as_ref().is_some_and(|m|m.key().logical_id==logical)
    }
    pub(super) fn permits_research_scope(&self,scope:&TranscriptScope)->bool{
        self.independent_workspace_id.is_none()||(scope.project_id.is_none()&&scope.task_id.is_none())
    }
    // Resident evidence actors are launch-bound and tool-free. A later
    // transcript association alone cannot qualify an ordinary conversation.
    pub(super) fn reviewed_tool_free_task(&self,scope:&TranscriptScope)->bool{
        self.catalog.is_none()&&self.independent_workspace_id.is_none()&&self.task_attempt.as_ref().is_some_and(|task|
            scope.project_id.as_deref()==Some(task.project_id.as_str())&&scope.project_revision==Some(task.project_revision)
            &&scope.task_id.as_deref()==Some(task.task_id.as_str())&&scope.task_attempt_id.as_deref()==Some(task.run_id.as_str()))
    }
    /// Independent compaction may only observe a real independently launched
    /// actor. Merely filing an unrelated transcript with the empty scope
    /// cannot manufacture the workspace identity of a reviewed launch.
    pub(super) fn reviewed_independent_idle(&self,chat:&str)->bool{
        self.independent_workspace_id.as_deref()==Some(chat)&&self.task_attempt.is_none()
            &&self.permits_new_attempt()&&!self.awaiting_worker&&self.provider.is_none()
            &&self.review.is_none()&&self.disclosure.is_none()
    }
    pub(super) fn enabled(&self)->bool{self.catalog.is_some()}
    pub(super) fn authorized(&self)->bool{self.live.as_ref().is_none_or(|g|g())}
    // Snapshot the existing host authority only; an observer must call it
    // outside State locks, not infer a new role/grant from liveness.
    pub(super) fn authority_guard(&self)->Option<crate::acp::OwnedTurnGuard>{self.live.clone()}
    pub(super) fn config_current(&self,revision:u64)->bool{self.machine.as_ref().is_some_and(|m|m.binding().config_revision==revision)}
    pub(super) fn permits_new_attempt(&self)->bool{self.machine.as_ref().is_none_or(|m|m.phase()==LoopPhase::Terminal)}
    pub(super) fn can_advance(&self,turn:u64)->bool{!self.enabled()||self.boundary==Some(turn)}
    pub(super) fn take_receipt(&mut self)->Option<LoopTerminal>{self.receipt.take()}
    fn apply(&mut self,event:LoopEvent)->Result<Option<LoopPermit>>{
        let m=self.machine.as_mut().context("No reviewed logical attempt")?;
        let effects=m.apply(&m.key().clone(),Instant::now(),event)?;
        let mut permit=None;
        for e in effects{
            match e{
                LoopEffect::DispatchProvider{turn,permit:p,..}=>{self.provider=Some((turn,p));self.disclosure=None;}
                LoopEffect::ReviewXmlTool{ticket,call}=>{self.provider=None;self.review=Some((ticket,call));}
                LoopEffect::ExecuteXmlTool{permit:p,..}=>{self.review=None;self.awaiting_worker=true;permit=Some(p);}
                LoopEffect::ReviewXmlResult{ticket,wire,..}=>{self.disclosure=Some((ticket,wire));}
                LoopEffect::Terminal(t)=>{self.receipt=Some(t);self.review=None;self.disclosure=None;self.provider=None;}
                LoopEffect::PauseQueue|LoopEffect::StopWorker=>{self.provider=None;self.review=None;self.disclosure=None;}
                LoopEffect::PermitNativeTool{permit:p,..}=>{permit=Some(p);}
                LoopEffect::ReplyNative{permit:p,reply}=>{p.claim_native_reply(&reply)?;permit=Some(p);}

            }
        }
        Ok(permit)
    }
    pub(super) fn begin(&mut self,status:&SessionStatus,scope:&Option<TranscriptScope>,turn:u64,wire:&str,claim:Option<&str>,previous:Option<u64>)->Result<()>{
        let Some((tools,requires))=&self.catalog else{ensure!(previous.is_none(),"XML not selected");return Ok(())};
        ensure!(self.authorized(),"Reviewed logical scope revoked");
        #[cfg(any(test,feature="interactive-test-lane"))]
        ensure!(self.fixture_lifetime.as_ref().is_none_or(FixtureLifetime::live),"Fixture attempt lifetime expired");
        if let Some(previous)=previous{
            ensure!(self.config_current(status.config_revision),"Reviewed configuration changed");
            let(ticket,saved)=self.disclosure.as_ref().context("No result approved for disclosure")?;
            ensure!(ticket.turn()==previous&&saved==wire,"XML result or turn changed");
            self.apply(LoopEvent::DecideXmlDisclosure{ticket:ticket.clone(),approved:true,next_turn:turn})?;
        }else{
            ensure!(self.machine.as_ref().is_none_or(|m|m.phase()==LoopPhase::Terminal),"Previous logical turn is still open");
            let origin=claim.map_or(StartOrigin::OwnerReviewed,|id|StartOrigin::QueueReviewed{entry_id:id.into()});
            // Project/scope, provider generation, launch and exact tools are frozen.
            // A missing project here is possible only for low-level callers;
            // task-bound scheduler launches must use their native lifecycle.
            if let Some(task)=&self.task_attempt{
                ensure!(scope.as_ref().is_some_and(|s|s.project_id.as_deref()==Some(task.project_id.as_str())&&s.project_revision==Some(task.project_revision)&&s.task_id.as_deref()==Some(task.task_id.as_str())&&s.task_attempt_id.as_deref()==Some(task.run_id.as_str())),"Exact task attempt scope changed");
                ensure!(claim.is_none()&&*requires,"Scheduled task must have exact completion control");
            }else{ensure!(self.protocol!=LoopProtocol::Xml||scope.as_ref().is_none_or(|s|s.task_attempt_id.is_none()),"XML scheduler requires bound attempt");}
            let binding=LoopBinding{local_id:status.local_id.clone(),session_epoch:status.session_epoch.clone(),profile_id:status.binding.profile_id.clone(),
                profile_revision:status.binding.profile_revision,config_revision:status.config_revision,protocol:self.protocol,
                authority_fingerprint:payload_sha256(&serde_json::to_vec(&(&status.binding,scope,&status.session_epoch,tools))?),
                task_attempt:self.task_attempt.clone(),allowed_tools:tools.clone(),requires_completion_report:*requires};
            if let Some(chat)=self.independent_workspace_id.as_deref(){
                ensure!(scope.as_ref().is_none_or(|s|s.project_id.is_none()&&s.task_id.is_none())&&chat==status.local_id,
                    "Independent workspace authority changed");
            }
            let now=Instant::now();
            let policy=LoopPolicy::default();
            #[cfg(any(test,feature="interactive-test-lane"))]
            let policy=if let Some(lifetime)=self.fixture_lifetime.as_ref(){
                ensure!(lifetime.live(),"Fixture attempt lifetime expired");
                let remaining=lifetime.deadline().checked_duration_since(now).filter(|d|!d.is_zero()).context("Fixture attempt lifetime expired")?;
                LoopPolicy{attempt_timeout:remaining,..policy}
            }else{policy};
            // Controlled scheduler has one two-input cumulative budget,
            // not a fresh default 256-round/128MiB budget per logical input.
            #[cfg(feature="interactive-test-lane")]
            let policy=if self.controlled_fixture{
                use super::interactive_fixture::{CONTROLLED_MAX_ROUNDS,CONTROLLED_MAX_CALLS,CONTROLLED_MAX_BYTES};
                let (rounds,calls,bytes)=if let Some(previous)=self.machine.as_ref(){
                    let t=previous.terminal().context("Controlled prior logical terminal missing")?;
                    ensure!(t.reason==crate::agent_loop::TerminalReason::AwaitingOwnerInput&&t.initial_turn==Some(1),
                        "Controlled second input already consumed");
                    (t.provider_rounds,t.admitted_tool_calls,t.bounded_bytes)
                }else{(0,0,0)};
                LoopPolicy{max_provider_rounds:CONTROLLED_MAX_ROUNDS.checked_sub(rounds).context("Controlled provider budget exhausted")?,
                    max_tool_calls:CONTROLLED_MAX_CALLS.checked_sub(calls).context("Controlled tool budget exhausted")?,
                    max_bytes:CONTROLLED_MAX_BYTES.checked_sub(bytes).context("Controlled byte budget exhausted")?,..policy}
            }else{policy};
            let machine=LoopMachine::new(binding,policy,now)?;
            #[cfg(any(test,feature="interactive-test-lane"))]
            let machine=if self.fixture_interactive(){
                let machine=machine.with_interactive_owner_input()?;
                if self.machine.is_some(){
                    machine.with_fixture_logical_id(self.fixture_dispatch.take().context("Exact later fixture input is not reserved")?)?
                }else{machine}
            }else{machine};
            self.machine=Some(machine.with_independent_workspace(self.independent_workspace_id.clone())?);
            self.apply(LoopEvent::Start{turn,origin,input_sha256:payload_sha256(wire.as_bytes()),input_bytes:wire.len()})?;
        }
        ensure!(self.provider.as_ref().is_some_and(|(t,_)|*t==turn),"Logical turn refused dispatch");self.boundary=None;Ok(())
    }
    pub(super) fn claim_provider(&self,turn:u64,wire:&str)->Result<()>{
        if self.enabled(){ensure!(self.authorized(),"Session authority revoked");
            self.provider.as_ref().filter(|(t,_)|*t==turn).context("Stale provider dispatch")?.1.claim_payload(wire.as_bytes())?;}
        Ok(())
    }
    pub(super) fn provider_finished(&mut self,turn:u64,result:ProviderEnd){
        if self.apply(LoopEvent::ProviderFinished{turn,result}).is_err(){self.stop();}
        if self.machine.as_ref().is_some_and(|m|m.phase()==LoopPhase::Stopping){
            let _=self.apply(LoopEvent::StopAcknowledged{uncertain:true});
        }
    }
    /// The current provider command never entered its transport writer.
    /// This acknowledges only the local stop; it cannot attest a model reply.
    pub(super) fn cancel_before_dispatch(&mut self){
        if !self.enabled(){return;}
        self.stop();
        if !self.awaiting_worker&&self.machine.as_ref().is_some_and(|m|m.phase()==LoopPhase::Stopping){
            let _=self.apply(LoopEvent::StopAcknowledged{uncertain:false});
        }
    }
    pub(super) fn idle_tick(&mut self){if self.enabled(){let _=self.apply(LoopEvent::Tick);}}
    pub(super) fn revoke(&mut self){if self.enabled(){let _=self.apply(LoopEvent::AuthorityRevoked);}}
    pub(super) fn stop(&mut self){if self.enabled(){let _=self.apply(LoopEvent::Stop);}}
    pub(super) fn session_ended(&mut self){
        let awaiting_xml=self.awaiting_worker;
        self.stop();
        if awaiting_xml{return;}
        // Never label a detached XML worker as proven stopped/successful. Its
        // permit is invalid now; Uncertain prevents redispatch even on reopen.
        if self.machine.as_ref().is_some_and(|m|m.phase()==LoopPhase::Stopping){let _=self.apply(LoopEvent::StopAcknowledged{uncertain:true});}
    }
}
impl SessionManager{
    /// Host-side classification, independently of the last physical ACP reply.
    /// Never an authority to retry a mutation or declare scientific success.
    pub fn logical_terminal(&self,id:&str)->Option<LoopTerminal>{
        let s=self.entries.get(id)?.shared.lock().ok()?;
        s.logical.machine.as_ref()?.terminal().cloned()
    }
    pub fn xml_pending_call(&self,id:&str,turn:u64)->Option<XmlToolCall>{
        let s=self.entries.get(id)?.shared.lock().ok()?;
        let(t,c)=s.logical.review.as_ref()?;(t.turn()==turn&&s.result_guard.check_json(&c.arguments).is_ok()).then(||c.clone())
    }
    pub fn xml_authorize_tool(&self,id:&str,call:&XmlToolCall)->Result<XmlExecution>{
        let entry=self.entries.get(id).context("Unknown conversation")?;
        let mut s=entry.shared.lock().unwrap();
        ensure!(s.runtime_idle()&&s.logical.authorized()&&s.logical.config_current(s.status.config_revision),"XML authority changed");
        let(ticket,expected)=s.logical.review.as_ref().context("No XML tool pending")?;
        ensure!(expected==call,"XML call changed");
        s.result_guard.check_json(&call.arguments).map_err(|_|crate::acp::native_research_denied())?;
        let t=ticket.clone();let result=s.logical.apply(LoopEvent::DecideXmlTool{ticket:t,approved:true});
        s.publish_logical();let permit=result?.context("XML tool not admitted")?;permit.claim_tool(call)?;
        s.xml_tool_admitted();
        Ok(XmlExecution{permit,state:entry.shared.clone(),call:call.clone(),returned:false})
    }
    pub fn send_xml_continuation(&self,id:&str,turn:u64,wire:&str,visible:String,approved:bool)->Result<u64>{
        ensure!(approved&&!visible.trim().is_empty()&&visible.len()<=MAX_PROMPT&&wire.len()<=MAX_PROMPT,"Explicit bounded result disclosure required");
        let entry=self.entries.get(id).context("Unknown conversation")?;let mut s=entry.shared.lock().unwrap();
        let r=Self::send_locked(entry,&mut s,wire.into(),visible,vec![],None,Some(turn),false);
        s.publish_logical();r
    }
    /// Additional host-only release fence for an exact reviewed read result.
    /// The command worker rechecks this outside state locks and again after
    /// encoding at the actual ACP writer admission. It cannot admit a new
    /// tool, fresh prompt, different logical turn or arbitrary wire.
    pub fn send_xml_continuation_guarded(&self,id:&str,turn:u64,name:&str,wire:&str,visible:String,approved:bool,release:crate::acp::OwnedTurnGuard)->Result<u64>{
        ensure!(crate::agent_profiles::permission_class(name)==Some(crate::agent_profiles::PermissionClass::ScopedRead)
            &&crate::research_xml::session_read(name)&&wire.starts_with(&format!("<tool_result name=\"{name}\" id=\"")),
            "Only an exact scoped read result can carry a release guard");
        ensure!(approved&&!visible.trim().is_empty()&&visible.len()<=MAX_PROMPT&&wire.len()<=MAX_PROMPT&&release(),"Scoped read result disclosure unavailable");
        let entry=self.entries.get(id).context("Unknown conversation")?;let mut s=entry.shared.lock().unwrap();
        // Never evaluate a disk-backed host guard while holding this lock.
        // The existing logical admission binds exact wire bytes and turn.
        let r=Self::send_locked_reviewed(entry,&mut s,wire.into(),visible,vec![],None,Some(turn),false,false,Some(TurnRelease::XmlRead(release)));
        s.publish_logical();r
    }
    pub fn xml_withhold(&self,id:&str,turn:u64)->Result<()>{
        let entry=self.entries.get(id).context("Unknown conversation")?;let mut s=entry.shared.lock().unwrap();
        let e=if let Some((t,_))=&s.logical.review{
            ensure!(t.turn()==turn,"stale tool review");LoopEvent::DecideXmlTool{ticket:t.clone(),approved:false}
        }else if let Some((t,_))=&s.logical.disclosure{
            ensure!(t.turn()==turn,"stale result review");LoopEvent::DecideXmlDisclosure{ticket:t.clone(),approved:false,next_turn:0}
        }else{anyhow::bail!("No XML review pending")};
        s.logical.apply(e)?;s.publish_logical();Ok(())
    }
}

/// Never hold State while a host effect or owner dialog is executing. A
/// borrowed turn guard is atomic and safe under a project writer's lock.
pub(super) struct NativeHost(pub(super) std::sync::Weak<Mutex<State>>);
impl crate::acp::NativeLoopHost for NativeHost{
    fn authorize(&self,call:&XmlToolCall)->Result<LoopPermit>{
        let arc=self.0.upgrade().context("Session removed")?;let mut s=arc.lock().unwrap();
        let turn=s.status.active_turn.context("No active provider")?;
        ensure!(!s.cancel_requested&&s.logical.config_current(s.status.config_revision),"Turn or config revoked");
        let p=s.logical.apply(LoopEvent::NativeTool{turn,call:call.clone()})?.context("Native logical call refused")?;
        p.claim_tool(call)?;Ok(p)
    }
    fn returned(&self,p:&LoopPermit,result:ToolResult)->Result<LoopPermit>{
        let arc=self.0.upgrade().context("Session removed")?;let mut s=arc.lock().unwrap();
        s.logical.apply(LoopEvent::NativeResult{ticket:p.token().clone(),result})?.context("Native result cannot be disclosed")
    }
    fn sent(&self,p:&LoopPermit)->Result<()>{
        let arc=self.0.upgrade().context("Session removed")?;let mut s=arc.lock().unwrap();
        s.logical.apply(LoopEvent::NativeReplyAcknowledged{ticket:p.token().clone()})?;Ok(())
    }
}

/// The exact effect follows the worker, not its view: record a completion or
/// uncertainty even if the dialog closes or its response channel is dropped.
pub struct XmlExecution{permit:LoopPermit,state:Arc<Mutex<State>>,call:XmlToolCall,returned:bool}
impl XmlExecution{
    pub fn guard(&self)->LoopPermit{self.permit.clone()}
    pub fn finish(mut self,result:ToolResult)->Result<Option<String>>{
        self.returned=true;
        let mut s=self.state.lock().unwrap();s.logical.awaiting_worker=false;
        if !s.logical.authorized()||!s.logical.config_current(s.status.config_revision){let _=s.logical.apply(LoopEvent::AuthorityRevoked);}
        // Preserve exact, locally committed terminal identity. All other
        // blocked results stay local and must not be rendered by the GUI
        // caller (finish returns an error, not a fake successful receipt).
        let withheld=match &result{ToolResult::Returned(v)=>s.result_guard.check_json(v).is_err(),_=>false};
        let terminal=matches!(&result,ToolResult::Returned(v) if crate::reference_wire::terminal_receipt(&self.call.name,&self.call.arguments,v).is_some());
        let result=if withheld&&!terminal{ToolResult::Uncertain}else{result};
        let result=s.logical.apply(LoopEvent::XmlResult{ticket:self.permit.token().clone(),result});
        if s.logical.machine.as_ref().is_some_and(|m|m.phase()==LoopPhase::Stopping){
            // This API receives a returned tool-worker result, not a cancel-button event.
            let _=s.logical.apply(LoopEvent::StopAcknowledged{uncertain:true});
        }
        s.publish_logical();result?;
        if withheld{return Err(crate::execution_result_guard::Withheld.into());}
        Ok(s.logical.disclosure.as_ref().map(|(_,wire)|wire.clone()))
    }
}
impl Drop for XmlExecution{
    fn drop(&mut self){
        if self.returned{return;}
        if let Ok(mut s)=self.state.lock(){
            s.logical.awaiting_worker=false;
            let _=s.logical.apply(LoopEvent::XmlResult{ticket:self.permit.token().clone(),result:ToolResult::Uncertain});
            if s.logical.machine.as_ref().is_some_and(|m|m.phase()==LoopPhase::Stopping){let _=s.logical.apply(LoopEvent::StopAcknowledged{uncertain:true});}
            s.publish_logical();
        }
    }
}


#[cfg(test)]
mod independent_compaction_scope_tests{
    use super::*;
    #[test]
    fn independent_idle_requires_exact_launch_marker_and_no_local_effect(){
        let chat=uuid::Uuid::new_v4().to_string();let other=uuid::Uuid::new_v4().to_string();
        let generic=SessionLoop::new(None,None,None,None,None);
        assert!(!generic.reviewed_independent_idle(&chat));
        let mut actual=SessionLoop::new(Some((BTreeSet::from(["load".into()]),false)),None,None,Some(chat.clone()),Some(Arc::new(||true)));
        assert!(actual.reviewed_independent_idle(&chat));
        assert!(!actual.reviewed_independent_idle(&other));
        actual.awaiting_worker=true;
        assert!(!actual.reviewed_independent_idle(&chat));
    }
}
