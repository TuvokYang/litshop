//! Controlled, test-only same-worker continuation. Reuses the actual
//! SessionManager prompt queue, transcript, logical loop and ACP writer.
//! The fixture intent is deliberately in-memory; it is not the scheduler
//! journal, an owner API, a production task mode or a model capability.
use super::*;
use crate::agent_loop::{LoopTerminal,TaskAttemptBinding};
use std::sync::atomic::{AtomicBool,AtomicUsize,Ordering};

#[cfg(feature="interactive-test-lane")]
pub const CONTROLLED_MAX_ROUNDS:u32=32;
#[cfg(feature="interactive-test-lane")]
pub const CONTROLLED_MAX_CALLS:u32=32;
#[cfg(feature="interactive-test-lane")]
pub const CONTROLLED_MAX_BYTES:u64=1024*1024;
fn sha(bytes:&[u8])->String{format!("{:x}",Sha256::digest(bytes))}

#[derive(Clone,Debug,Eq,PartialEq)]
pub(super) struct FixtureReady{
    scope:TranscriptScope,task_revision:u64,epoch:String,remote_sha256:String,binding:SessionBinding,
    config_revision:u64,previous:LoopTerminal,next_turn:u64,started_count:u64,deadline:std::time::Instant,
}
impl FixtureReady{
    fn observe(s:&State)->Option<Self>{
        let ready=Self::observe_shape(s)?;
        s.logical.authorized().then_some(ready)
    }
    fn observe_shape(s:&State)->Option<Self>{
        if !s.logical.fixture_interactive()||!s.logical.config_current(s.status.config_revision)||!s.runtime_idle()||s.cancel_requested||s.queue.is_some()
            ||s.compacted_pending||s.fallback_prompt.is_some()||s.status.transcript_persist_failed
            ||s.history_truncated||!s.transcript_scope_frozen||s.turn_observer.is_some(){return None}
        #[cfg(target_os="linux")] if s.verification_job.is_some(){return None}
        let previous=s.logical.fixture_ready_shape()?;
        let scope=s.transcript_scope.as_ref()?.clone();let task=s.logical.fixture_task_binding()?;
        let completed=s.status.completed_turn?;
        let started=s.status.started_turn_count?;
        if previous.key.session_epoch!=s.status.session_epoch||previous.final_turn!=Some(completed)
            ||s.last_turn.as_ref().is_none_or(|t|t.turn!=completed||t.result.stop_reason!="end_turn")
            ||started==0||s.next_turn!=completed.checked_add(1)?
            ||scope.project_id.as_deref()!=Some(task.project_id.as_str())||scope.project_revision!=Some(task.project_revision)
            ||scope.task_id.as_deref()!=Some(task.task_id.as_str())||scope.task_attempt_id.as_deref()!=Some(task.run_id.as_str())
            ||task.run_id!=s.status.local_id{return None}
        Some(Self{scope,task_revision:task.task_revision,epoch:s.status.session_epoch.clone(),
            remote_sha256:sha(s.status.remote_id.as_ref()?.as_bytes()),binding:s.status.binding.clone(),
            config_revision:s.status.config_revision,previous,next_turn:s.next_turn,started_count:started,deadline:s.logical.fixture_deadline()?})
    }
    pub(super) fn matches(&self,s:&State)->bool{Self::observe(s).as_ref()==Some(self)}
    #[cfg(feature="interactive-test-lane")]
    fn matches_shape(&self,s:&State)->bool{Self::observe_shape(s).as_ref()==Some(self)}
    fn admitted(&self,s:&State,logical:&str)->bool{
        let task:Option<TaskAttemptBinding>=s.logical.fixture_task_binding();
        s.logical.fixture_lifetime().is_some_and(|lifetime|lifetime.deadline()==self.deadline&&lifetime.live())
            &&s.status.phase==SessionPhase::Running&&s.status.active_turn==Some(self.next_turn)&&!s.cancel_requested
            &&s.status.session_epoch==self.epoch&&s.transcript_scope.as_ref()==Some(&self.scope)
            &&s.status.remote_id.as_ref().is_some_and(|id|sha(id.as_bytes())==self.remote_sha256)
            &&s.status.binding==self.binding&&s.status.config_revision==self.config_revision
            &&task.is_some_and(|task|task.task_revision==self.task_revision)&&s.logical.fixture_logical_is(logical)
            &&s.status.started_turn_count==self.started_count.checked_add(1)
    }
}
/// Explicit cross-crate test lane only. The actual session was opened
/// from the move-only setup returned by the scheduler CAS. A ready witness
/// is never a new permission or a generic session command.
#[cfg(feature="interactive-test-lane")]
pub(super) struct ControlledInteractiveState{seal:String,ready_taken:bool}
#[cfg(feature="interactive-test-lane")]
impl ControlledInteractiveState{
    pub(super) fn new(seal:String)->Self{Self{seal,ready_taken:false}}
}
#[cfg(feature="interactive-test-lane")]
pub struct ControlledInteractiveReady{
    ready:FixtureReady,binding:crate::agent_loop::LoopBinding,seal:String,prefix_sha256:String,worker:std::sync::Weak<()>,
}
#[cfg(feature="interactive-test-lane")]
impl ControlledInteractiveReady{
    pub fn binding(&self)->&crate::agent_loop::LoopBinding{&self.binding}
    pub fn terminal(&self)->&LoopTerminal{&self.ready.previous}
    pub fn setup_sha256(&self)->&str{&self.seal}
    pub fn transcript_prefix_sha256(&self)->&str{&self.prefix_sha256}
    pub fn remote_sha256(&self)->&str{&self.ready.remote_sha256}
    pub fn started_count(&self)->u64{self.ready.started_count}
}
#[cfg(feature="interactive-test-lane")]
fn verified_ready_transcript(local:&str,ready:&FixtureReady)->Result<String>{
    use crate::{turn_telemetry::TurnOutcome,turn_transcript::TurnTranscriptStore};
    let last=ready.previous.final_turn.context("Verified physical end missing")?;
    ensure!(ready.previous.initial_turn==Some(1)&&last==ready.started_count&&last<=256
        &&u64::from(ready.previous.provider_rounds)==last,"Exact first logical transcript bounds");
    let store=TurnTranscriptStore::default_device()?;
    let mut commitment=Sha256::new();commitment.update(b"litshop.controlled-ready-transcript.v1");
    let mut bytes=0usize;
    for turn in 1..=last{
        let record=store.read(&ready.epoch,turn)?;
        let terminal=record.terminal.context("Exact first logical transcript incomplete")?;
        ensure!(record.start.local_id==local&&record.start.session_epoch==ready.epoch&&record.start.turn==turn
            &&record.start.scope==ready.scope&&terminal.outcome==TurnOutcome::Completed&&!terminal.truncated,
            "Exact first logical transcript changed");
        // Ordered immutable start/terminal receipts, no prompt text in the
        // witness. Existing read validates the start/terminal digest relation.
        let encoded=serde_json::to_vec(&(&record.start,&terminal))?;
        bytes=bytes.checked_add(encoded.len()).context("Transcript receipt size overflow")?;
        ensure!(bytes<=128*1024*1024,"Exact first logical transcript exceeds fixture bound");
        commitment.update(turn.to_be_bytes());commitment.update(Sha256::digest(encoded));
    }
    Ok(format!("{:x}",commitment.finalize()))
}
#[cfg(feature="interactive-test-lane")]
fn same_guard(a:&crate::acp::OwnedTurnGuard,b:&Option<crate::acp::OwnedTurnGuard>)->bool{
    b.as_ref().is_some_and(|b|Arc::ptr_eq(a,b))
}
#[cfg(feature="interactive-test-lane")]
impl ControlledInteractiveReady{
    fn matches_shape(&self,entry:&Entry,s:&State)->bool{
        !entry.worker.is_finished()&&entry.worker_liveness.strong_count()>0
            &&entry.worker_liveness.ptr_eq(&self.worker)
            &&s.controlled_interactive.as_ref().is_some_and(|c|c.ready_taken&&c.seal==self.seal)
            &&self.ready.matches_shape(s)&&s.logical.fixture_loop_binding().as_ref()==Some(&self.binding)
    }
}
#[cfg(feature="interactive-test-lane")]
impl SessionManager{
    /// Test feature, explicit host-only bridge from the sole reviewed CAS.
    /// It uses the real ordinary owned worker startup, sealed setup and
    /// configured absolute lifetime; no historical reattach or new grant.
    pub fn open_controlled_interactive_fixture(&mut self,local_id:String,review:AgentLaunchReview,
        choices:Vec<AcpConfigChoice>,sealed:crate::acp::ReviewedTaskSetup,lifetime:std::time::Duration)->Result<()>{
        ensure!(sealed.task_binding().run_id==local_id,"Controlled interactive setup attempt changed");
        sealed.revalidate(&self.result_guard())?;
        let mut setup=sealed.into_setup();
        setup.controlled_interactive_lifetime=Some(lifetime);
        self.open_new_with_setup(local_id,review,choices,setup,true,|_|None)
    }
    pub fn controlled_interactive_worker_live(&self,id:&str)->bool{
        self.entries.get(id).is_some_and(|entry|!entry.worker.is_finished()&&entry.worker_liveness.strong_count()>0
            &&entry.shared.lock().is_ok_and(|s|s.controlled_interactive.is_some()
            &&s.logical.fixture_lifetime().is_some_and(|lifetime|lifetime.live())))
    }
    /// Exact move-only, once-per-actor Ready witness. The state lock is
    /// released before reading actual archive bytes and rechecked after.
    /// Physical Ready during XML review or disclosure is not eligible.
    pub fn take_controlled_interactive_ready(&self,id:&str)->Result<Option<ControlledInteractiveReady>>{
        let entry=self.entries.get(id).context("Controlled interactive actor missing")?;
        if entry.worker.is_finished()||entry.worker_liveness.strong_count()==0{return Ok(None)}
        let (ready,binding,seal,authority)={
            let s=entry.shared.lock().map_err(|_|anyhow::anyhow!("Controlled interactive actor unavailable"))?;
            let control=s.controlled_interactive.as_ref().context("Not a controlled interactive actor")?;
            if control.ready_taken{return Ok(None)}
            let Some(ready)=FixtureReady::observe_shape(&s)else{return Ok(None)};
            let binding=s.logical.fixture_loop_binding().context("Exact live logical task binding missing")?;
            let authority=s.logical.authority_guard().context("Actual reviewed task authority missing")?;
            (ready,binding,control.seal.clone(),authority)
        };
        ensure!(authority(),"Controlled interactive authority unavailable");
        let prefix_sha256=verified_ready_transcript(id,&ready)?;
        ensure!(authority(),"Controlled interactive authority changed");
        let mut s=entry.shared.lock().map_err(|_|anyhow::anyhow!("Controlled interactive actor unavailable"))?;
        ensure!(!entry.worker.is_finished()&&entry.worker_liveness.strong_count()>0&&ready.matches_shape(&s)
            &&same_guard(&authority,&s.logical.authority_guard())
            &&s.logical.fixture_loop_binding().as_ref()==Some(&binding),"Controlled interactive Ready changed during archive verification");
        let control=s.controlled_interactive.as_mut().context("Controlled interactive actor changed")?;
        ensure!(!control.ready_taken&&control.seal==seal,"Controlled interactive Ready already consumed or launch changed");
        control.ready_taken=true;
        Ok(Some(ControlledInteractiveReady{ready,binding,seal,prefix_sha256,worker:entry.worker_liveness.clone()}))
    }
    /// Historical witness alone grants nothing; parked state must remain
    /// the same exact live recipient and unexpired logical terminal.
    pub fn controlled_interactive_ready_current(&self,id:&str,witness:&ControlledInteractiveReady)->bool{
        self.entries.get(id).is_some_and(|entry|{
            let authority=entry.shared.lock().ok().and_then(|s|{
                if !witness.matches_shape(entry,&s){return None}
                s.logical.authority_guard()
            });
            let Some(authority)=authority else{return false};
            // No project/profile/lease callback under the State lock.
            authority()&&entry.shared.lock().is_ok_and(|s|witness.matches_shape(entry,&s)
                &&same_guard(&authority,&s.logical.authority_guard()))
        })
    }
    /// Test only, monotonic advancement to the immutable original deadline.
    pub fn expire_controlled_interactive_ready(&self,id:&str,witness:&ControlledInteractiveReady)->Result<()>{
        ensure!(self.controlled_interactive_ready_current(id,witness),"Stale controlled interactive expiry");
        let entry=self.entries.get(id).context("Controlled interactive actor missing")?;
        let s=entry.shared.lock().map_err(|_|anyhow::anyhow!("Controlled interactive actor unavailable"))?;
        ensure!(witness.matches_shape(entry,&s),"Stale controlled interactive expiry");
        s.logical.fixture_lifetime().context("Controlled interactive lifetime missing")?.advance_to_deadline();
        Ok(())
    }
}


#[cfg(feature="interactive-test-lane")]
pub struct ControlledCompletedTurn{
    first:FixtureReady,terminal:LoopTerminal,seal:String,prefix_sha256:String,final_sha256:String,
    native_output_sha256:Option<String>,
}
#[cfg(feature="interactive-test-lane")]
impl ControlledCompletedTurn{
    pub fn terminal(&self)->&LoopTerminal{&self.terminal}
    pub fn first_terminal(&self)->&LoopTerminal{&self.first.previous}
    pub fn setup_sha256(&self)->&str{&self.seal}
    pub fn transcript_prefix_sha256(&self)->&str{&self.prefix_sha256}
    pub fn final_transcript_sha256(&self)->&str{&self.final_sha256}
    pub fn native_output_sha256(&self)->Option<&str>{self.native_output_sha256.as_deref()}
    pub fn remote_sha256(&self)->&str{&self.first.remote_sha256}
    pub fn config_revision(&self)->u64{self.first.config_revision}
    pub fn local_id(&self)->&str{self.first.scope.task_attempt_id.as_deref().unwrap_or("")}
}
#[cfg(feature="interactive-test-lane")]
impl SessionManager{
    /// Actual logical completion, separate from writer admission. Verify
    /// same attached actor and full exact persisted physical transcript;
    /// the scheduler still must validate actual lifecycle report and reap.
    pub fn controlled_completed_turn(&self,id:&str,ready:&ControlledInteractiveReady)->Result<ControlledCompletedTurn>{
        use crate::{agent_loop::TerminalReason,turn_telemetry::TurnOutcome,turn_transcript::TurnTranscriptStore};
        let entry=self.entries.get(id).context("Controlled completion actor unavailable")?;
        let observe=|s:&State|->Result<(LoopTerminal,crate::acp::OwnedTurnGuard)>{
            let t=s.logical.fixture_terminal().context("Actual logical terminal absent")?;
            let final_turn=t.final_turn.context("Actual final turn absent")?;
            ensure!(!entry.worker.is_finished()&&entry.worker_liveness.ptr_eq(&ready.worker)
                &&s.controlled_interactive.as_ref().is_some_and(|c|c.ready_taken&&c.seal==ready.seal)
                &&s.runtime_idle()&&!s.cancel_requested&&!s.status.transcript_persist_failed
                &&s.status.local_id==id&&s.status.session_epoch==ready.ready.epoch
                &&s.status.remote_id.as_ref().is_some_and(|v|sha(v.as_bytes())==ready.ready.remote_sha256)
                &&s.transcript_scope.as_ref()==Some(&ready.ready.scope)&&s.status.binding==ready.ready.binding
                &&s.status.config_revision==ready.ready.config_revision
                &&s.logical.fixture_loop_binding().as_ref()==Some(&ready.binding)
                &&s.logical.fixture_lifetime().is_some_and(|life|life.deadline()==ready.ready.deadline&&life.live())
                &&t.reason==TerminalReason::Completed&&t.provider_end_turn_verified&&t.lifecycle_report.is_some()
                &&t.key.session_epoch==ready.ready.epoch&&t.key.logical_id!=ready.ready.previous.key.logical_id
                &&t.initial_turn==Some(ready.ready.next_turn)&&final_turn>=ready.ready.next_turn
                &&final_turn-ready.ready.next_turn+1==u64::from(t.provider_rounds)
                &&s.status.completed_turn==Some(final_turn)&&s.status.started_turn_count==Some(final_turn)
                &&s.last_turn.as_ref().is_some_and(|v|v.turn==final_turn&&v.result.stop_reason=="end_turn"),
                "Exact actual controlled final terminal unavailable");
            Ok((t,s.logical.authority_guard().context("Controlled final authority unavailable")?))
        };
        let (terminal,authority)=observe(&*entry.shared.lock().map_err(|_|anyhow::anyhow!("Controlled actor unavailable"))?)?;
        ensure!(authority()&&verified_ready_transcript(id,&ready.ready)?==ready.prefix_sha256,"First actual transcript changed");
        let final_turn=terminal.final_turn.context("Actual final turn absent")?;
        ensure!(final_turn<=256,"Controlled final transcript bound");
        let store=TurnTranscriptStore::default_device()?;
        let mut commitment=Sha256::new();commitment.update(b"litshop.controlled-final-transcript.v1");commitment.update(ready.prefix_sha256.as_bytes());
        let mut bytes=0usize;let mut native_output_sha256=None;
        for turn in ready.ready.next_turn..=final_turn{
            let record=store.read(&ready.ready.epoch,turn)?;
            let end=record.terminal.context("Actual second logical turn transcript incomplete")?;
            ensure!(record.start.local_id==id&&record.start.session_epoch==ready.ready.epoch&&record.start.turn==turn
                &&record.start.scope==ready.ready.scope&&end.outcome==TurnOutcome::Completed&&!end.truncated,"Actual second transcript changed");
            if turn==final_turn&&ready.binding.protocol==crate::agent_loop::LoopProtocol::Native{
                native_output_sha256=Some(sha(end.assistant_text.as_bytes()));
            }
            let encoded=serde_json::to_vec(&(&record.start,&end))?;
            bytes=bytes.checked_add(encoded.len()).context("Final transcript length overflow")?;
            ensure!(bytes<=128*1024*1024,"Controlled final transcript exceeds bound");
            commitment.update(turn.to_be_bytes());commitment.update(Sha256::digest(encoded));
        }
        let (now,current)=observe(&*entry.shared.lock().map_err(|_|anyhow::anyhow!("Controlled actor unavailable"))?)?;
        ensure!(now==terminal&&Arc::ptr_eq(&authority,&current)&&authority(),"Actual controlled terminal changed");
        Ok(ControlledCompletedTurn{first:ready.ready.clone(),terminal,seal:ready.seal.clone(),prefix_sha256:ready.prefix_sha256.clone(),
            final_sha256:format!("{:x}",commitment.finalize()),native_output_sha256})
    }
}

/// Exact frozen, host-private metadata for one owner continuation only.
/// This is not a schema, authorization or persisted journal receipt.
#[derive(Clone,Debug,Eq,PartialEq)]
struct WriterIdentity{
    ready:FixtureReady,request:String,logical_id:String,bound_sha256:String,
}
/// Held only by the real worker's one test-only Command::Turn release.
/// The expected cancel generation was captured in the original Ready
/// reservation. No caller can set the actual admission bit.
struct PreparedWriterWitness{
    identity:WriterIdentity,expected_generation:crate::acp::CancelHandle,
    publish:mpsc::SyncSender<BoundWriterWitness>,
}
struct BoundWriterWitness{
    identity:WriterIdentity,actual_generation:crate::acp::CancelHandle,
}
/// Move-only historical observation, not provider acknowledgement, proof of
/// an OS write, live authority, or a durable scheduler grant.
struct WriterReceipt{identity:WriterIdentity}
/// One bounded channel, one bound handle, at most one positive receipt.
/// An unknown/false bit cannot imply unsent or authorize a retry.
struct WriterObserver{
    expected:WriterIdentity,receiver:mpsc::Receiver<BoundWriterWitness>,
    bound:Option<BoundWriterWitness>,consumed:bool,
}
impl WriterObserver{
    fn take(&mut self,expected:&WriterIdentity)->Result<Option<WriterReceipt>>{
        ensure!(&self.expected==expected,"Stale exact fixture writer request");
        if self.consumed{return Ok(None)}
        if self.bound.is_none(){
            match self.receiver.try_recv(){
                Ok(bound)=>{
                    ensure!(bound.identity==self.expected,"Fixture writer identity changed");
                    self.bound=Some(bound);
                }
                Err(mpsc::TryRecvError::Empty|mpsc::TryRecvError::Disconnected)=>return Ok(None),
            }
        }
        if !self.bound.as_ref().is_some_and(|bound|bound.actual_generation.observed_writer_admission()==Some(true)){return Ok(None)}
        let bound=self.bound.take().expect("proven fixture writer admission");
        self.consumed=true;
        Ok(Some(WriterReceipt{identity:bound.identity}))
    }
}

/// A positive queue-bit observation from the exact existing ACP writer.
/// The fields are private and this move-only receipt is not a provider
/// acknowledgment. Research consumes it in its exclusive journal lane.
#[cfg(feature="interactive-test-lane")]
pub struct ControlledWriterReceipt(WriterReceipt);
#[cfg(feature="interactive-test-lane")]
impl ControlledWriterReceipt{
    pub fn request_id(&self)->&str{&self.0.identity.request}
    pub fn logical_id(&self)->&str{&self.0.identity.logical_id}
    pub fn physical_turn(&self)->u64{self.0.identity.ready.next_turn}
    pub fn started_count(&self)->u64{self.0.identity.ready.started_count+1}
    pub fn bound_wire_sha256(&self)->&str{&self.0.identity.bound_sha256}
    pub fn local_id(&self)->&str{self.0.identity.ready.scope.task_attempt_id.as_deref().unwrap_or("")}
    pub fn epoch(&self)->&str{&self.0.identity.ready.epoch}
}
#[cfg(feature="interactive-test-lane")]
pub struct ControlledWriterObservation(WriterObserver);
#[cfg(feature="interactive-test-lane")]
impl ControlledWriterObservation{
    pub fn take_admitted(&mut self)->Result<Option<ControlledWriterReceipt>>{
        let exact=self.0.expected.clone();
        Ok(self.0.take(&exact)?.map(ControlledWriterReceipt))
    }
}

impl PreparedWriterWitness{
    fn bind(self,s:&State,dispatch:&crate::acp::CancelHandle,request:&str,logical:&str,turn:u64,bound:&str)->Result<()>{
        let wanted=&self.identity;
        ensure!(wanted.request==request&&wanted.logical_id==logical&&wanted.ready.next_turn==turn
            &&wanted.bound_sha256==sha(bound.as_bytes())&&wanted.ready.admitted(s,logical)
            &&self.expected_generation.same_prompt_generation(dispatch)
            &&s.cancel.as_ref().is_some_and(|current|current.same_prompt_generation(dispatch))
            &&dispatch.observed_writer_admission()==Some(false),
            "Fixture writer generation, request or actual claimed payload changed");
        // Publish the exact generation only, not positive admission. The
        // actual AcpClient writer sets its bit later under its own mutex.
        // try_send is nonblocking and the bounded observer owns no worker.
        self.publish.try_send(BoundWriterWitness{identity:self.identity,actual_generation:dispatch.clone()})
            .map_err(|_|anyhow::anyhow!("Exact fixture writer observer unavailable"))
    }
}
struct PreparedFixture{
    id:String,ready:FixtureReady,request:String,logical_id:String,text:String,bound:String,
    environment:Option<EnvironmentDelivery>,generation:crate::acp::CancelHandle,
    lifetime:session_logical::FixtureLifetime,
}
/// Cross-crate test lane: exact once-reserved frozen owner message. The
/// fields remain private; this is not a transport intent or journal permit.
/// Only the sole reviewed scheduler may consume it with its actual CAS.
#[cfg(feature="interactive-test-lane")]
pub struct ControlledPreparedOwnerInput{
    prepared:PreparedFixture,owner_input_sha256:String,bound_wire_sha256:String,
    prefix_sha256:String,seal:String,worker:std::sync::Weak<()>,
}
#[cfg(feature="interactive-test-lane")]
impl ControlledPreparedOwnerInput{
    pub fn request_id(&self)->&str{&self.prepared.request}
    pub fn logical_id(&self)->&str{&self.prepared.logical_id}
    pub fn owner_input_sha256(&self)->&str{&self.owner_input_sha256}
    /// Display only the exact already-projected owner text in this test
    /// lane. The frozen provider/environment wire remains private.
    pub fn reviewed_safe_owner_input(&self)->&str{&self.prepared.text}
    pub fn bound_wire_sha256(&self)->&str{&self.bound_wire_sha256}
    pub fn bound_bytes(&self)->usize{self.prepared.bound.len()}
}
#[cfg(feature="interactive-test-lane")]
impl SessionManager{
    /// Host-generated stable request identity, exact existing held Ready.
    /// Snapshot lock-local state, then compute disclosure/host environment
    /// and verify actual persisted transcript outside the actor mutex.
    /// Reserve only after the exact structural cursor is rechecked.
    pub fn prepare_controlled_owner_input(&self,id:&str,ready:&ControlledInteractiveReady,request_id:String,input:&str)
        ->Result<ControlledPreparedOwnerInput>{
        ensure!(uuid::Uuid::parse_str(&request_id).is_ok_and(|v|v.to_string()==request_id&&v.get_version_num()==4),"Invalid host owner message identity");
        let entry=self.entries.get(id).context("Unknown controlled actor")?;
        let (authority,generation,lifetime,guard,env,usage,caps,budget)={
            let s=entry.shared.lock().map_err(|_|anyhow::anyhow!("Controlled actor unavailable"))?;
            ensure!(ready.matches_shape(entry,&s)&&s.logical.fixture_reservation_available(),"Exact owner input window unavailable");
            let generation=s.cancel.as_ref().context("Exact writer generation unavailable")?.clone();
            ensure!(generation.observed_writer_admission()==Some(false),"Writer generation already admitted or unknown");
            (s.logical.authority_guard().context("Reviewed authority missing")?,generation,
                s.logical.fixture_lifetime().context("Attempt lifetime missing")?,s.result_guard.clone(),s.environment.clone(),s.status.usage.clone(),
                s.status.negotiated.as_ref().context("Exact prompt capabilities unavailable")?.prompt_capabilities,s.status.host_context_budget)
        };
        ensure!(authority()&&lifetime.live(),"Reviewed owner input authority unavailable");
        ensure!(verified_ready_transcript(id,&ready.ready)?==ready.prefix_sha256,"Controlled transcript prefix changed");
        let project=ready.ready.scope.project_id.as_deref().and_then(|x|uuid::Uuid::parse_str(x).ok());
        let text=guard.project_prompt_for_scope(input,project)?;
        ensure!(!text.trim().is_empty()&&text.len()<=MAX_PROMPT,"Invalid controlled owner input");
        let environment=env.as_ref().map(|e|e.prepare(&usage)).transpose()?;
        let data=environment.as_ref().filter(|d|!d.data.is_empty()).map(|d|d.data.as_str());
        let bound=prompt_content::scoped_binding(&text,&[],caps,data)?;
        guard.check_bytes(bound.as_bytes())?;
        budget.admit(usage.context.as_ref().map(|u|(u.used,u.size)),bound.len())?;
        ensure!(authority()&&lifetime.live(),"Reviewed owner input authority changed");
        let logical_id=uuid::Uuid::new_v4().to_string();
        let mut s=entry.shared.lock().map_err(|_|anyhow::anyhow!("Controlled actor unavailable"))?;
        ensure!(ready.matches_shape(entry,&s)&&same_guard(&authority,&s.logical.authority_guard())
            &&s.status.host_context_budget==budget&&s.status.negotiated.as_ref().is_some_and(|c|c.prompt_capabilities==caps)
            &&match (&env,&s.environment){(Some(a),Some(b))=>Arc::ptr_eq(a,b),(None,None)=>true,_=>false}
            &&s.cancel.as_ref().is_some_and(|c|c.same_prompt_generation(&generation))
            &&generation.observed_writer_admission()==Some(false),"Exact owner input state changed after preparation");
        s.status.host_context_budget.admit(s.status.usage.context.as_ref().map(|u|(u.used,u.size)),bound.len())?;
        s.logical.reserve_fixture_shape(request_id.clone(),logical_id.clone())?;
        Ok(ControlledPreparedOwnerInput{owner_input_sha256:sha(text.as_bytes()),bound_wire_sha256:sha(bound.as_bytes()),
            prefix_sha256:ready.prefix_sha256.clone(),seal:ready.seal.clone(),worker:ready.worker.clone(),
            prepared:PreparedFixture{id:id.into(),ready:ready.ready.clone(),request:request_id,logical_id,text,bound,environment,generation,lifetime}})
    }
    /// Pre-CAS check: current same reserved actor, archive bytes and live
    /// disclosed wire. No callback/disk read under State lock; no replay.
    pub fn controlled_owner_input_current(&self,id:&str,ready:&ControlledInteractiveReady,input:&ControlledPreparedOwnerInput)->bool{
        let p=&input.prepared;
        if p.id!=id||p.ready!=ready.ready||input.seal!=ready.seal||input.prefix_sha256!=ready.prefix_sha256
            ||!input.worker.ptr_eq(&ready.worker)||sha(p.text.as_bytes())!=input.owner_input_sha256
            ||sha(p.bound.as_bytes())!=input.bound_wire_sha256{return false}
        let Some(entry)=self.entries.get(id)else{return false};
        let exact=|s:&State|ready.matches_shape(entry,s)&&s.logical.fixture_reserved(&p.request,&p.logical_id)
            &&s.cancel.as_ref().is_some_and(|c|c.same_prompt_generation(&p.generation))
            &&p.generation.observed_writer_admission()==Some(false)
            &&s.status.host_context_budget.admit(s.status.usage.context.as_ref().map(|u|(u.used,u.size)),p.bound.len()).is_ok();
        let Some((authority,guard))=entry.shared.lock().ok().and_then(|s|{
            if !exact(&s){return None}
            Some((s.logical.authority_guard()?,s.result_guard.clone()))
        })else{return false};
        let project=p.ready.scope.project_id.as_deref().and_then(|x|uuid::Uuid::parse_str(x).ok());
        authority()&&p.lifetime.live()
            &&verified_ready_transcript(id,&p.ready).is_ok_and(|sha|sha==input.prefix_sha256)
            &&guard.project_prompt_for_scope(&p.text,project).is_ok_and(|visible|visible==p.text)
            &&guard.check_bytes(p.bound.as_bytes()).is_ok()&&authority()
            &&entry.shared.lock().is_ok_and(|s|exact(&s)&&same_guard(&authority,&s.logical.authority_guard()))
    }
    /// Test-only pre-Intent abandonment. The sole Research scheduler has
    /// established that no durable owner intent exists. Consume this
    /// exact prepared token, recheck the identical physical/Ready state,
    /// and clear only its never-dispatched reservation. No prompt or
    /// transcript changes; the original lifetime and limits are retained.
    pub fn abandon_controlled_owner_input(&self,id:&str,ready:&ControlledInteractiveReady,input:ControlledPreparedOwnerInput)->Result<()>{
        ensure!(self.controlled_owner_input_current(id,ready,&input),"Exact prepared owner input changed before abandonment");
        let entry=self.entries.get(id).context("Controlled actor unavailable")?;
        let p=&input.prepared;
        let authority={
            let s=entry.shared.lock().map_err(|_|anyhow::anyhow!("Controlled actor unavailable"))?;
            ensure!(ready.matches_shape(entry,&s)&&s.logical.fixture_reserved(&p.request,&p.logical_id)
                &&s.cancel.as_ref().is_some_and(|c|c.same_prompt_generation(&p.generation))
                &&p.generation.observed_writer_admission()==Some(false),"Owner reservation is no longer pre-dispatch");
            s.logical.authority_guard().context("Controlled owner authority unavailable")?
        };
        ensure!(authority()&&p.lifetime.live()&&verified_ready_transcript(id,&p.ready)?==input.prefix_sha256,"Owner abandonment authority or transcript changed");
        let mut s=entry.shared.lock().map_err(|_|anyhow::anyhow!("Controlled actor unavailable"))?;
        ensure!(ready.matches_shape(entry,&s)&&same_guard(&authority,&s.logical.authority_guard())
            &&s.logical.fixture_reserved(&p.request,&p.logical_id)
            &&s.cancel.as_ref().is_some_and(|c|c.same_prompt_generation(&p.generation))
            &&p.generation.observed_writer_admission()==Some(false)&&p.lifetime.live(),
            "Owner reservation changed before local abandonment");
        s.logical.abandon_fixture_shape(&p.request,&p.logical_id)
    }
    /// Consumes exactly the prepared reserved window. The sole Research
    /// owner must retain its original mutable writer while awaiting the
    /// returned admission observation. No retry on any error or absence.
    pub fn release_controlled_owner_input(&self,id:&str,ready:&ControlledInteractiveReady,
        input:ControlledPreparedOwnerInput,host_guard:crate::acp::OwnedTurnGuard,
        writer_guard:crate::acp::OwnedTurnGuard)->Result<(u64,ControlledWriterObservation)>{
        ensure!(host_guard()&&self.controlled_owner_input_current(id,ready,&input),"Committed controlled owner input unavailable");
        let ControlledPreparedOwnerInput{prepared:p,owner_input_sha256,bound_wire_sha256,prefix_sha256,seal,worker}=input;
        ensure!(sha(p.text.as_bytes())==owner_input_sha256&&sha(p.bound.as_bytes())==bound_wire_sha256&&seal==ready.seal,
            "Committed controlled owner wire changed");
        let entry=self.entries.get(id).context("Unknown controlled actor")?;
        let (authority,guard)={
            let s=entry.shared.lock().map_err(|_|anyhow::anyhow!("Controlled actor unavailable"))?;
            ensure!(ready.matches_shape(entry,&s)&&s.logical.fixture_reserved(&p.request,&p.logical_id),
                "Reserved controlled actor changed");
            (s.logical.authority_guard().context("Controlled actor authority unavailable")?,s.result_guard.clone())
        };
        let state=Arc::downgrade(&entry.shared);
        let exact_ready=p.ready.clone();let logical=p.logical_id.clone();
        let local=id.to_owned();let input_text=p.text.clone();let bound=p.bound.clone();let life=p.lifetime.clone();
        let project=p.ready.scope.project_id.as_deref().and_then(|x|uuid::Uuid::parse_str(x).ok());
        // Same immutable archive prefix and real current role/lifecycle are
        // checked outside the State mutex before the journal and wire.
        let current=Arc::new(move||{
            if !host_guard()||!authority()||!life.live()||worker.strong_count()==0{return false}
            let actor=||state.upgrade().is_some_and(|a|a.lock().is_ok_and(|s|
                exact_ready.admitted(&s,&logical)&&same_guard(&authority,&s.logical.authority_guard())));
            actor()&&verified_ready_transcript(&local,&exact_ready).is_ok_and(|v|v==prefix_sha256)
                &&guard.project_prompt_for_scope(&input_text,project).is_ok_and(|v|v==input_text)
                &&guard.check_bytes(bound.as_bytes()).is_ok()&&host_guard()&&authority()&&actor()
        }) as crate::acp::OwnedTurnGuard;
        let before_journal=current.clone();
        let before_writer=Arc::new(move||current()&&writer_guard()&&current()) as crate::acp::OwnedTurnGuard;
        let identity=WriterIdentity{ready:p.ready.clone(),request:p.request.clone(),logical_id:p.logical_id.clone(),bound_sha256:bound_wire_sha256};
        let (publish,receiver)=mpsc::sync_channel(1);
        let witness=PreparedWriterWitness{identity:identity.clone(),expected_generation:p.generation,publish};
        let observer=WriterObserver{expected:identity,receiver,bound:None,consumed:false};
        let release=FixtureRelease{ready:p.ready,request:p.request,logical_id:p.logical_id,bound:p.bound,
            environment:p.environment,before_journal,before_writer,witness:Some(witness)};
        let mut s=entry.shared.lock().map_err(|_|anyhow::anyhow!("Controlled actor unavailable"))?;
        ensure!(ready.matches_shape(entry,&s)&&s.logical.fixture_reserved(&release.request,&release.logical_id),
            "Reserved controlled actor changed before queue admission");
        let turn=Self::send_locked_reviewed(entry,&mut s,p.text.clone(),p.text,vec![],None,None,true,true,Some(TurnRelease::InteractiveFixture(release)))?;
        Ok((turn,ControlledWriterObservation(observer)))
    }

}
/// Move-only fixture intent. The digest is observed before actual queue
/// admission, but there is no claim of crash-safe scheduler persistence.
struct FixtureIntent{prepared:PreparedFixture,bound_sha256:String}
pub(super) struct FixtureRelease{
    pub(super) ready:FixtureReady,pub(super) request:String,pub(super) logical_id:String,
    pub(super) bound:String,pub(super) environment:Option<EnvironmentDelivery>,
    pub(super) before_journal:crate::acp::OwnedTurnGuard,pub(super) before_writer:crate::acp::OwnedTurnGuard,
    witness:Option<PreparedWriterWitness>,
}
impl FixtureRelease{
    /// Called only by the actual worker after exact logical payload claim.
    /// No second call can bind another generation to this intention.
    pub(super) fn bind_writer(&mut self,s:&State,dispatch:&crate::acp::CancelHandle,turn:u64,bound:&str)->Result<()>{
        self.witness.take().context("Fixture writer witness already moved")?
            .bind(s,dispatch,&self.request,&self.logical_id,turn,bound)
    }
}
impl SessionManager{
    fn enable_fixture_interactive(&self,id:&str,scope:&TranscriptScope,max_lifetime:std::time::Duration)->Result<()>{
        let entry=self.entries.get(id).context("Unknown fixture actor")?;
        let mut s=entry.shared.lock().unwrap();
        ensure!(entry.worker_liveness.strong_count()>0&&s.runtime_idle()&&s.status.started_turn_count==Some(0)
            &&s.next_turn==1&&s.transcript_scope.as_ref()==Some(scope)&&s.queue.is_none()&&!s.compacted_pending,
            "Exact unopened fixture task input unavailable");
        s.logical.enable_interactive_fixture(max_lifetime)
    }
    fn prepare_fixture_continuation(&self,id:&str,input:&str)->Result<PreparedFixture>{
        let entry=self.entries.get(id).context("Unknown fixture actor")?;
        let mut s=entry.shared.lock().unwrap();
        ensure!(entry.worker_liveness.strong_count()>0&&s.logical.fixture_reservation_available(),"Fixture worker/Ready window unavailable");
        let ready=FixtureReady::observe(&s).context("No fresh logical fixture input")?;
        let lifetime=s.logical.fixture_lifetime().context("Fixture attempt lifetime unavailable")?;
        let generation=s.cancel.as_ref().context("Fixture writer generation unavailable")?.clone();
        ensure!(generation.observed_writer_admission()==Some(false),"Fixture writer generation already admitted or unknown");
        let project=ready.scope.project_id.as_deref().and_then(|x|uuid::Uuid::parse_str(x).ok());
        let text=s.result_guard.project_prompt_for_scope(input,project)?;
        ensure!(!text.trim().is_empty()&&text.len()<=MAX_PROMPT,"Invalid fixture input");
        // Capture the exact actual wire/environment before the proposed
        // claim and intent. It is never projected a second time at send.
        let environment=s.environment.as_ref().map(|e|e.prepare(&s.status.usage)).transpose()?;
        let data=environment.as_ref().filter(|d|!d.data.is_empty()).map(|d|d.data.as_str());
        let caps=s.status.negotiated.as_ref().context("Fixture capabilities missing")?.prompt_capabilities;
        let bound=prompt_content::scoped_binding(&text,&[],caps,data)?;
        s.result_guard.check_bytes(bound.as_bytes())?;
        s.status.host_context_budget.admit(s.status.usage.context.as_ref().map(|u|(u.used,u.size)),bound.len())?;
        let request=uuid::Uuid::new_v4().to_string();let logical_id=uuid::Uuid::new_v4().to_string();
        s.logical.reserve_fixture(request.clone(),logical_id.clone())?;
        Ok(PreparedFixture{id:id.into(),ready,request,logical_id,text,bound,environment,generation,lifetime})
    }
    fn approve_fixture_intent(&self,prepared:PreparedFixture,approved:bool)->Result<FixtureIntent>{
        let entry=self.entries.get(&prepared.id).context("Unknown fixture actor")?;
        let s=entry.shared.lock().unwrap();
        ensure!(approved&&entry.worker_liveness.strong_count()>0&&prepared.ready.matches(&s)
            &&s.logical.fixture_reserved(&prepared.request,&prepared.logical_id)
            &&s.cancel.as_ref().is_some_and(|current|current.same_prompt_generation(&prepared.generation))
            &&prepared.generation.observed_writer_admission()==Some(false),"Stale/denied fixture intent");
        s.result_guard.check_bytes(prepared.bound.as_bytes())?;
        let bound_sha256=sha(prepared.bound.as_bytes());
        Ok(FixtureIntent{prepared,bound_sha256})
    }
    fn send_fixture_intent(&self,intent:FixtureIntent,authority:Arc<AtomicBool>,journal:Arc<AtomicUsize>,writer:Arc<AtomicUsize>,allow_writer:bool,expire_at_writer:bool)->Result<(u64,WriterObserver)>{
        let FixtureIntent{prepared:p,bound_sha256}=intent;
        ensure!(sha(p.bound.as_bytes())==bound_sha256,"Fixture intent payload changed");
        let entry=self.entries.get(&p.id).context("Unknown fixture actor")?;
        ensure!(authority.load(Ordering::Acquire)&&entry.worker_liveness.strong_count()>0,"Fixture authority unavailable");
        let state=Arc::downgrade(&entry.shared);let life=entry.worker_liveness.clone();
        let before_journal={
            let authority=authority.clone();let life=life.clone();let ready=p.ready.clone();let logical=p.logical_id.clone();
            Arc::new(move||{
                let ok=authority.load(Ordering::Acquire)&&life.strong_count()>0
                    &&state.upgrade().is_some_and(|s|s.lock().is_ok_and(|s|ready.admitted(&s,&logical)));
                if ok{journal.fetch_add(1,Ordering::SeqCst);}ok
            }) as crate::acp::OwnedTurnGuard
        };
        // Actual writer-admission hook must not acquire the State lock. The
        // existing worker verifies exact bound logical payload immediately
        // before the transport call and its cancellation gate.
        let lifetime=p.lifetime;
        let before_writer=Arc::new(move||{
            let ok=authority.load(Ordering::Acquire)&&life.strong_count()>0;
            if ok{writer.fetch_add(1,Ordering::SeqCst);}
            // Advance the fixture monotonic clock to the already-fixed
            // deadline without sleeping. The actual worker's separate
            // absolute deadline fence must recheck after this callback.
            if ok&&expire_at_writer{lifetime.advance_to_deadline();}
            ok&&allow_writer
        }) as crate::acp::OwnedTurnGuard;
        let identity=WriterIdentity{ready:p.ready.clone(),request:p.request.clone(),logical_id:p.logical_id.clone(),bound_sha256};
        let (publish,receiver)=mpsc::sync_channel(1);
        let witness=PreparedWriterWitness{identity:identity.clone(),expected_generation:p.generation,publish};
        let observer=WriterObserver{expected:identity,receiver,bound:None,consumed:false};
        let release=FixtureRelease{ready:p.ready,request:p.request,logical_id:p.logical_id,bound:p.bound,
            environment:p.environment,before_journal,before_writer,witness:Some(witness)};
        let mut s=entry.shared.lock().unwrap();
        let turn=Self::send_locked_reviewed(entry,&mut s,p.text.clone(),p.text,vec![],None,None,true,true,Some(TurnRelease::InteractiveFixture(release)))?;
        Ok((turn,observer))
    }
}

#[cfg(all(test,target_os="linux"))]
mod tests{
    use super::*;
    use crate::{acp::AcpNativeTools,agent_profiles::{AgentProfile,ResearchTransport},turn_transcript::{TranscriptSummary,TurnTranscriptStore}};
    use std::{fs,path::Path,time::{Duration,Instant}};
    use serde_json::json;

    const PEER:&str=r#"
import json,sys,os
mode=sys.argv[1]
remote='interactive-owned-peer'
ext='litshop.researchTools'
rounds=0
def emit(v): print(json.dumps(v),flush=True)
def chunk(text):
    emit({'jsonrpc':'2.0','method':'session/update','params':{'sessionId':remote,'update':{'sessionUpdate':'agent_message_chunk','content':{'type':'text','text':text}}}})
def complete_args():
    return {'outcome':'completed','report':'reviewed final fixture','checklist':[],'dependencies':[]}
def tool(name,id,args):
    wire=json.dumps(args).replace('&','&amp;').replace('<','&lt;').replace('>','&gt;').replace('"','&quot;').replace("'",'&apos;')
    return '<tool_call name="'+name+'" id="'+id+'"><arguments>'+wire+'</arguments></tool_call>'
for line in sys.stdin:
    v=json.loads(line); method=v.get('method'); p=v.get('params',{}); i=v.get('id')
    if method=='initialize':
        caps={'sessionCapabilities':{'systemPrompt':{}}}
        if mode=='native': caps['_meta']={ext:{'version':1}}
        r={'protocolVersion':1,'agentCapabilities':caps,'authMethods':[]}
    elif method=='session/new':
        assert p['systemPrompt']['content'][0]['text']=='Fixture frozen owner prompt'
        assert os.path.isabs(p['cwd']) and not os.listdir(p['cwd'])
        r={'sessionId':remote}
    elif method=='session/prompt':
        assert p['sessionId']==remote
        rounds+=1
        blocks=p['prompt']
        if rounds==1:
            assert len(blocks)==2 and blocks[0]['text'].endswith('fixture-observation-1')
            assert blocks[-1]['text']=='First owner input'
            chunk('Intermediate real response' if mode=='native' else tool('get_item','read1',{'id':'fixture'}))
        elif mode=='xml' and rounds==2:
            assert len(blocks)==1 and blocks[0]['text'].startswith('<tool_result')
            chunk('Intermediate real response')
        else:
            assert rounds==(2 if mode=='native' else 3)
            assert len(blocks)==2 and blocks[0]['text'].endswith('fixture-observation-2')
            assert blocks[-1]['text']=='Second owner input'
            if mode=='native':
                turn=p['_meta'][ext]['turnId']
                emit({'jsonrpc':'2.0','id':742,'method':'_litshop/research/call','params':{'sessionId':remote,'turnId':turn,'callId':'final','name':'complete','arguments':complete_args()}})
                response=json.loads(sys.stdin.readline())
                assert response['id']==742 and response['result']['value']['report_recorded'] is True
                chunk('Final real response')
            else: chunk(tool('complete','final',complete_args()))
        r={'stopReason':'end_turn'}
    elif method=='session/close':
        r={}
    else: raise ValueError(method)
    if i is not None: emit({'jsonrpc':'2.0','id':i,'result':r})
"#;

    struct Environment{prepared:Arc<AtomicUsize>,acked:Arc<AtomicUsize>}
    impl TurnEnvironment for Environment{
        fn prepare(&self,_:&SessionUsageSnapshot)->Result<EnvironmentDelivery>{
            let n=self.prepared.fetch_add(1,Ordering::SeqCst)+1;let ack=self.acked.clone();
            Ok(EnvironmentDelivery{data:format!("fixture-observation-{n}"),acknowledge:Box::new(move||{ack.fetch_add(1,Ordering::SeqCst);})})
        }
    }
    fn wait(manager:&SessionManager,id:&str,ready:impl Fn(&SessionStatus)->bool)->Result<SessionStatus>{
        let deadline=Instant::now()+Duration::from_secs(20);
        loop{
            let status=manager.status(id).context("Fixture actor disappeared")?;
            if ready(&status){return Ok(status)}
            ensure!(!matches!(status.phase,SessionPhase::Failed|SessionPhase::Closed)&&Instant::now()<deadline,"Controlled interactive fixture terminal or timeout");
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    fn read_archive(project:&str,task:&str)->Result<Vec<(TranscriptSummary,Value,Value)>>{
        let store=TurnTranscriptStore::default_device()?;
        let mut rows=store.list_task_before(project,task,16,None)?;
        rows.sort_by_key(|r|r.turn);
        rows.into_iter().map(|row|{
            let record=store.read(&row.session_epoch,row.turn)?;
            Ok((row,serde_json::to_value(record.start)?,serde_json::to_value(record.terminal)?))
        }).collect()
    }
    // Obtain the real pre-dispatch generation from SessionManager's
    // actual owned worker. This test never writes the admission bit.
    fn writer_generation(manager:&SessionManager,run:&str)->crate::acp::CancelHandle{
        manager.entries[run].shared.lock().unwrap().cancel.as_ref().expect("Owned ready worker cancellation generation").clone()
    }
    fn assert_writer_retired(manager:&SessionManager,run:&str,previous:&crate::acp::CancelHandle){
        let current=writer_generation(manager,run);
        assert_eq!(previous.observed_writer_admission(),Some(true),"actual ACP writer queue accepted prior prompt");
        assert!(!previous.same_prompt_generation(&current),"actual prompt retired its generation");
        assert_eq!(current.observed_writer_admission(),Some(false),"new generation has not entered writer");
    }

    fn run(mode:&str,root:&Path,scenario:&str)->Result<()>{
        let deny_after_intent=scenario=="native-denial";
        let deny_at_writer=scenario=="native-writer-denial";
        let expire_parked=scenario=="native-park-expiry";
        let expire_after_intent=scenario=="native-intent-expiry";
        let expire_at_writer=scenario=="native-writer-expiry";
        let script=root.join("peer.py");fs::write(&script,PEER)?;
        let run=uuid::Uuid::new_v4().to_string();let project=uuid::Uuid::new_v4().to_string();let task=uuid::Uuid::new_v4().to_string();
        let scope=TranscriptScope{project_id:Some(project.clone()),project_revision:Some(3),task_id:Some(task.clone()),task_attempt_id:Some(run.clone())};
        let binding=TaskAttemptBinding{project_id:project.clone(),project_revision:3,task_id:task.clone(),task_revision:5,run_id:run.clone()};
        let authority=Arc::new(AtomicBool::new(true));let completed=Arc::new(AtomicUsize::new(0));
        let (profile_transport,setup)=if mode=="native"{
            let completed=completed.clone();
            let native=AcpNativeTools::new_guarded(vec![crate::lifecycle_wire::definition("complete").unwrap()],move|name,_,live|{
                ensure!(name=="complete"&&live()&&completed.fetch_add(1,Ordering::SeqCst)==0,"Duplicate fixture completion");
                Ok(json!({"report_recorded":true,"terminal":true,"success_verified":false}))
            })?;
            (ResearchTransport::Native,AcpSessionSetup::new(Some(native),Some("Fixture frozen owner prompt".into()))?)
        }else{
            (ResearchTransport::Xml,AcpSessionSetup::new(None,Some("Fixture frozen owner prompt".into()))?.with_xml_loop(&["get_item".into(),"complete".into()],true)?)
        };
        let live=authority.clone();
        let setup=setup.for_task(binding)?.with_session_authority_guard(move||live.load(Ordering::Acquire));
        let mut profile=AgentProfile::new("Owned interactive fixture".into(),Path::new("/usr/bin/python3").canonicalize()?)?;
        profile.args=vec![script.to_str().context("Fixture script path")?.into(),mode.into()];
        profile.research_transport=profile_transport;profile.timeout_seconds=12;
        let mut manager=SessionManager::new();
        let launch=profile.review()?;
        let sealed=setup.freeze_reviewed_task_setup(launch.effective_tool_transport()?,&manager.result_guard())?;
        assert_eq!(sealed.task_binding().run_id,run);
        assert_eq!(sealed.task_binding().task_revision,5);
        assert_eq!(sealed.digest().len(),64);
        manager.open_new_with_setup(run.clone(),launch,vec![],sealed.into_setup(),true,|_|None)?;
        let opened=wait(&manager,&run,|s|s.phase==SessionPhase::Ready)?;
        let worker=manager.entries[&run].worker_liveness.clone();
        let prepared=Arc::new(AtomicUsize::new(0));let acked=Arc::new(AtomicUsize::new(0));
        manager.bind_turn_environment(&run,&opened.session_epoch,&scope,Arc::new(Environment{prepared:prepared.clone(),acked:acked.clone()}))?;
        manager.enable_fixture_interactive(&run,&scope,Duration::from_secs(60))?;
        let lifetime=manager.entries[&run].shared.lock().unwrap().logical.fixture_lifetime().context("Missing attempt lifetime")?;
        assert!(lifetime.live());
        assert!(manager.prepare_fixture_continuation(&run,"Too early").is_err());
        let first_generation=writer_generation(&manager,&run);
        assert_eq!(first_generation.observed_writer_admission(),Some(false));
        assert!(first_generation.same_prompt_generation(&writer_generation(&manager,&run)));
        assert_eq!(manager.send(&run,"First owner input".into(),true)?,1);
        wait(&manager,&run,|s|s.phase==SessionPhase::Ready&&s.completed_turn==Some(1))?;
        assert_writer_retired(&manager,&run,&first_generation);
        assert_eq!(manager.entries[&run].shared.lock().unwrap().logical.fixture_machine_deadline(),Some(lifetime.deadline()));
        let first_terminal_turn=if mode=="xml"{
            assert!(manager.logical_terminal(&run).is_none(),"physical Ready cannot admit fresh input");
            assert!(manager.prepare_fixture_continuation(&run,"Premature XML input").is_err());
            let call=manager.xml_pending_call(&run,1).context("Missing actual XML tool frame")?;
            let effect=manager.xml_authorize_tool(&run,&call)?;
            let wire=effect.finish(ToolResult::Returned(json!({"item":"fixture"})))?.context("Missing XML result disclosure")?;
            assert!(manager.prepare_fixture_continuation(&run,"While result pending").is_err());
            let xml_generation=writer_generation(&manager,&run);
            assert_eq!(xml_generation.observed_writer_admission(),Some(false));
            assert_eq!(manager.send_xml_continuation(&run,1,&wire,"Reviewed fixture tool result".into(),true)?,2);
            wait(&manager,&run,|s|s.phase==SessionPhase::Ready&&s.completed_turn==Some(2))?;
            assert_writer_retired(&manager,&run,&xml_generation);
            assert_eq!(manager.entries[&run].shared.lock().unwrap().logical.fixture_machine_deadline(),Some(lifetime.deadline()));
            assert_eq!(first_generation.observed_writer_admission(),Some(true));
            2
        }else{1};
        let prior=manager.logical_terminal(&run).context("Missing exact intermediate logical receipt")?;
        assert_eq!(prior.reason,TerminalReason::AwaitingOwnerInput);
        assert!(prior.lifecycle_report.is_none()&&prior.provider_end_turn_verified&&!prior.queue_may_advance);
        let before_archive=read_archive(&project,&task)?;
        assert_eq!(before_archive.len(),first_terminal_turn as usize);
        assert!(before_archive.iter().all(|(r,_,_)|r.session_epoch==opened.session_epoch&&r.scope==scope));
        assert!(manager.send(&run,"Generic bypass".into(),true).is_err());
        assert_eq!(prepared.load(Ordering::SeqCst),1);
        if expire_parked{
            // Deterministic monotonic clock advancement to the original
            // absolute deadline while the actual worker is physically idle.
            assert_eq!(manager.owned_worker_count(),1);assert!(worker.strong_count()>0);
            lifetime.advance_to_deadline();
            assert!(!lifetime.live());
            assert!(manager.prepare_fixture_continuation(&run,"Expired parked input").is_err());
            assert!(manager.send(&run,"No generic restart".into(),true).is_err());
            assert!(manager.enable_fixture_interactive(&run,&scope,Duration::from_secs(60)).is_err(),"cannot reset parked deadline");
            assert_eq!(manager.logical_terminal(&run),Some(prior));
            assert_eq!(read_archive(&project,&task)?,before_archive);
            assert_eq!(manager.owned_worker_count(),1);
            assert!(manager.forget_closed(&run).is_err(),"expired predecessor is still an actual owned worker");
            assert_eq!(manager.owned_worker_count(),1);assert!(worker.strong_count()>0);
            manager.close(&run)?;
            assert_eq!(manager.owned_worker_count(),1,"requesting close does not release owned worker");
            wait(&manager,&run,|s|s.phase==SessionPhase::Closed)?;
            let deadline=Instant::now()+Duration::from_secs(5);
            while !manager.worker_reaped(&run,&opened.session_epoch){ensure!(Instant::now()<deadline,"expired parked worker not reaped");std::thread::sleep(Duration::from_millis(10));}
            assert_eq!(manager.owned_worker_count(),1,"returned worker still counted until joined");
            manager.forget_closed(&run)?;
            assert_eq!(manager.owned_worker_count(),0);assert_eq!(completed.load(Ordering::SeqCst),0);
            return Ok(())
        }
        let next=manager.prepare_fixture_continuation(&run,"Second owner input")?;
        let logical=next.logical_id.clone();let digest=sha(next.bound.as_bytes());
        assert_ne!(logical,prior.key.logical_id);
        assert!(next.bound.contains("fixture-observation-2")&&next.bound.contains("Second owner input"));
        assert_eq!(prepared.load(Ordering::SeqCst),2);
        assert!(manager.prepare_fixture_continuation(&run,"Competing input").is_err());
        assert!(manager.send(&run,"Competing generic input".into(),true).is_err());
        assert_eq!(prepared.load(Ordering::SeqCst),2);
        let mut stale=next.ready.clone();stale.epoch=uuid::Uuid::new_v4().to_string();
        assert!(!stale.matches(&manager.entries[&run].shared.lock().unwrap()));
        let mut stale=next.ready.clone();stale.config_revision+=1;
        assert!(!stale.matches(&manager.entries[&run].shared.lock().unwrap()));
        let intent=manager.approve_fixture_intent(next,true)?;
        assert_eq!(intent.bound_sha256,digest);
        let journal=Arc::new(AtomicUsize::new(0));let writer=Arc::new(AtomicUsize::new(0));
        let owner_generation=writer_generation(&manager,&run);
        assert_eq!(owner_generation.observed_writer_admission(),Some(false));
        assert!(!owner_generation.same_prompt_generation(&first_generation));
        if deny_after_intent||expire_after_intent{
            if expire_after_intent{lifetime.advance_to_deadline();assert!(!lifetime.live());}
            // Refuse the actual later send at the fixture host-approval
            // gate after its in-memory intent. This is not a claim of
            // durable scheduler rejection/recovery or provider dispatch.
            assert!(manager.send_fixture_intent(intent,Arc::new(AtomicBool::new(!deny_after_intent)),journal.clone(),writer.clone(),true,false).is_err());
            assert_eq!(journal.load(Ordering::SeqCst),0);assert_eq!(writer.load(Ordering::SeqCst),0);
            assert_eq!(owner_generation.observed_writer_admission(),Some(false));
            assert!(owner_generation.same_prompt_generation(&writer_generation(&manager,&run)));
            assert_eq!(read_archive(&project,&task)?,before_archive);
            assert!(manager.prepare_fixture_continuation(&run,"No replay after refused intent").is_err());
            assert_eq!(acked.load(Ordering::SeqCst),1);
            manager.close(&run)?;
            wait(&manager,&run,|s|s.phase==SessionPhase::Closed)?;
            let deadline=Instant::now()+Duration::from_secs(5);
            while !manager.worker_reaped(&run,&opened.session_epoch){ensure!(Instant::now()<deadline,"denied fixture worker not reaped");std::thread::sleep(Duration::from_millis(10));}
            manager.forget_closed(&run)?;
            return Ok(())
        }
        let expected=WriterIdentity{ready:intent.prepared.ready.clone(),request:intent.prepared.request.clone(),logical_id:logical.clone(),bound_sha256:digest.clone()};
        // No worker-bound generation, whether the channel is empty or
        // disconnected, can produce an admission observation.
        let (never_publish,never_receive)=mpsc::sync_channel(1);
        let mut never=WriterObserver{expected:expected.clone(),receiver:never_receive,bound:None,consumed:false};
        assert!(never.take(&expected)?.is_none());drop(never_publish);
        assert!(never.take(&expected)?.is_none());
        let (turn,mut observer)=manager.send_fixture_intent(intent,authority.clone(),journal.clone(),writer.clone(),!deny_at_writer,expire_at_writer)?;
        assert_eq!(turn,first_terminal_turn+1);
        for wrong in {
            let mut v=vec![];
            let mut b=expected.clone();b.request=uuid::Uuid::new_v4().to_string();v.push(b);
            let mut b=expected.clone();b.logical_id=uuid::Uuid::new_v4().to_string();v.push(b);
            let mut b=expected.clone();b.ready.epoch=uuid::Uuid::new_v4().to_string();v.push(b);
            let mut b=expected.clone();b.ready.config_revision+=1;v.push(b);
            let mut b=expected.clone();b.ready.next_turn+=1;v.push(b);
            let mut b=expected.clone();b.bound_sha256="0".repeat(64);v.push(b);
            v
        }{assert!(observer.take(&wrong).is_err(),"stale observer must not consume or gain another receipt");}
        if deny_at_writer||expire_at_writer{
            // Unlike the earlier pre-mailbox refusal, the actual worker
            // reached its exact payload claim and final writer release.
            // The guard declines before this generation enters ACP queue.
            wait(&manager,&run,|s|s.phase==SessionPhase::Failed)?;
            assert!(journal.load(Ordering::SeqCst)>0&&writer.load(Ordering::SeqCst)>0);
            if expire_at_writer{assert!(!lifetime.live(),"clock advanced at actual writer boundary");}
            assert_eq!(manager.entries[&run].shared.lock().unwrap().logical.fixture_machine_deadline(),Some(lifetime.deadline()));
            assert_eq!(owner_generation.observed_writer_admission(),Some(false));
            assert!(observer.take(&expected)?.is_none());
            assert!(observer.bound.as_ref().is_some_and(|bound|bound.actual_generation.same_prompt_generation(&owner_generation)));
            assert!(!observer.consumed);
            assert_eq!(completed.load(Ordering::SeqCst),0);assert_eq!(acked.load(Ordering::SeqCst),1);
            let archive=read_archive(&project,&task)?;
            assert_eq!(&archive[..before_archive.len()],before_archive.as_slice());
            assert_eq!(archive.len(),before_archive.len()+1,"local owner input is retained even though writer refused");
            assert!(manager.send(&run,"No automatic retry".into(),true).is_err());
            let deadline=Instant::now()+Duration::from_secs(5);
            while !manager.worker_reaped(&run,&opened.session_epoch){ensure!(Instant::now()<deadline,"late denied fixture worker not reaped");std::thread::sleep(Duration::from_millis(10));}
            assert!(observer.take(&expected)?.is_none(),"late observation cannot turn a refused writer generation into admission");
            manager.forget_closed(&run)?;
            return Ok(())
        }
        let status=wait(&manager,&run,|s|s.phase==SessionPhase::Ready&&s.completed_turn==Some(turn))?;
        // Poll deliberately after retirement: this exact old generation is
        // historical evidence only, never a receipt for the next generation.
        let receipt=observer.take(&expected)?.context("Actual fixture writer admission absent")?;
        assert_eq!(receipt.identity,expected);
        assert!(observer.take(&expected)?.is_none(),"once-only observation already consumed");
        assert_writer_retired(&manager,&run,&owner_generation);
        assert_eq!(manager.entries[&run].shared.lock().unwrap().logical.fixture_machine_deadline(),Some(lifetime.deadline()),
            "second actual LoopMachine must keep first absolute attempt deadline");
        assert_eq!(first_generation.observed_writer_admission(),Some(true));
        assert_eq!(status.session_epoch,opened.session_epoch);assert_eq!(status.remote_id,opened.remote_id);
        assert!(worker.ptr_eq(&manager.entries[&run].worker_liveness)&&worker.strong_count()>0);
        if mode=="xml"{
            let call=manager.xml_pending_call(&run,turn).context("Missing actual XML final report")?;
            assert_eq!(call.name,"complete");
            assert!(manager.xml_authorize_tool(&run,&call)?.finish(ToolResult::Returned(json!({
                "report_recorded":true,"terminal":true,"success_verified":false})))?.is_none());
            completed.fetch_add(1,Ordering::SeqCst);
        }
        let terminal=manager.logical_terminal(&run).context("Missing final logical receipt")?;
        assert_eq!(terminal.key.logical_id,logical);assert_eq!(terminal.key.session_epoch,opened.session_epoch);
        assert_eq!(terminal.reason,TerminalReason::Completed);
        assert_eq!(terminal.lifecycle_report,Some(crate::lifecycle_wire::CompletionOutcome::Completed));
        assert!(!terminal.queue_may_advance);
        assert_eq!(completed.load(Ordering::SeqCst),1);
        assert_eq!(prepared.load(Ordering::SeqCst),2);assert_eq!(acked.load(Ordering::SeqCst),2);
        assert!(journal.load(Ordering::SeqCst)>0&&writer.load(Ordering::SeqCst)>0);
        let after_archive=read_archive(&project,&task)?;
        assert_eq!(&after_archive[..before_archive.len()],before_archive.as_slice());
        assert_eq!(after_archive.len(),turn as usize);
        assert_eq!(after_archive.last().unwrap().1["user_text"],"Second owner input");
        assert!(manager.prepare_fixture_continuation(&run,"No third input").is_err());
        assert!(manager.send(&run,"No ordinary restart".into(),true).is_err());
        manager.close(&run)?;
        wait(&manager,&run,|s|s.phase==SessionPhase::Closed)?;
        let deadline=Instant::now()+Duration::from_secs(5);
        while !manager.worker_reaped(&run,&opened.session_epoch){ensure!(Instant::now()<deadline,"fixture worker not reaped");std::thread::sleep(Duration::from_millis(10));}
        manager.forget_closed(&run)?;
        Ok(())
    }
    #[test]
    #[ignore="actual isolated Native/XML same-worker continuation proof; no durable scheduler intent"]
    fn actual_same_worker_interactive_fixture()->Result<()>{
        const MODE:&str="LITSHOP_TEST_INTERACTIVE_FIXTURE_MODE";
        const ROOT:&str="LITSHOP_TEST_INTERACTIVE_FIXTURE_ROOT";
        const SELECTOR:&str="acp_sessions::interactive_fixture::tests::actual_same_worker_interactive_fixture";
        if let (Ok(mode),Some(root))=(std::env::var(MODE),std::env::var_os(ROOT)){
            return run(if mode.starts_with("native"){"native"}else{&mode},Path::new(&root),&mode)
        }
        for mode in ["native","xml","native-denial","native-writer-denial","native-park-expiry","native-intent-expiry","native-writer-expiry"]{
            let temp=tempfile::tempdir()?;
            let root=temp.path().canonicalize()?;
            for leaf in ["config","cache","data","home","tmp"]{fs::create_dir(root.join(leaf))?;}
            let result=std::process::Command::new(std::env::current_exe()?)
                .args(["--exact",SELECTOR,"--ignored","--nocapture"])
                .env_clear().env("PATH","/usr/bin:/bin").env("HOME",root.join("home"))
                .env("XDG_CONFIG_HOME",root.join("config")).env("XDG_CACHE_HOME",root.join("cache"))
                .env("XDG_DATA_HOME",root.join("data")).env("TMPDIR",root.join("tmp"))
                .env(MODE,mode).env(ROOT,&root).output()?;
            ensure!(result.status.success()&&String::from_utf8_lossy(&result.stdout).contains("1 passed"),
                "Actual fixture failed ({mode}): {} {}",String::from_utf8_lossy(&result.stdout),String::from_utf8_lossy(&result.stderr));
        }
        Ok(())
    }
}
