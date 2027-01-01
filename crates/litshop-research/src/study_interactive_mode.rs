//! Additive interactive attempt receipt schema. Stage 1 is deliberately
//! non-admitting: the current runtime has no actual same-worker next-turn
//! owner permit. The sole scheduler can validate a historical receipt but
//! cannot append a new mode marker in production or accept its final success.
//! A controlled test-only reviewed host CAS commits Running+mode without
//! starting an incomplete provider launch.
use super::*;
use crate::{prompt_framework::PromptGraphAttemptReceipt,study_project::StudyAgentRole};
#[path="study_interactive_owner_turn.rs"] mod owner_turn;
pub(super) use owner_turn::OwnerTurnEvent;

#[derive(Clone,Debug,Eq,PartialEq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct InteractiveLimits{
    max_logical_inputs:u16,
    max_provider_rounds:u32,
    max_tool_calls:u32,
    max_bytes:u64,
    max_lifetime_ms:u64,
}
impl InteractiveLimits{
    fn validate(&self)->Result<()>{
        ensure!((2..=16).contains(&self.max_logical_inputs)
            &&self.max_provider_rounds>=u32::from(self.max_logical_inputs)&&self.max_provider_rounds<=256
            &&(1..=256).contains(&self.max_tool_calls)&&self.max_bytes>0&&self.max_bytes<=128*1024*1024
            &&(60_000..=86_400_000).contains(&self.max_lifetime_ms),
            "Invalid interactive attempt limits");
        Ok(())
    }
}
/// The absence of a mode marker always means existing OneShot semantics.
/// A dedicated resident remains separately governed by its own journal.
#[derive(Clone,Debug,Default,Eq,PartialEq,Serialize,Deserialize)]
#[serde(tag="mode",rename_all="snake_case",deny_unknown_fields)]
pub(super) enum ExecutionMode{
    #[default] OneShot,
    Interactive{limits:InteractiveLimits},
}

/// Optional evidence for a genuine reviewed first-launch CAS. Historical
/// Stage1 receipts omit this field, preserving their canonical bytes.
#[derive(Clone,Debug,Eq,PartialEq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
struct ReviewedLaunchSeal{
    pending_revision:u64,setup_sha256:String,domain_schema_sha256:String,owner_rules_sha256:String,descriptor_reviewed:bool,
}
/// Exact already recorded Running attempt, not an owner approval token.
/// A future host must validate its move-only review in the same transaction
/// as Running and mode admission. No profile payload, path or system prompt
/// is duplicated in this receipt.
#[derive(Clone,Debug,Eq,PartialEq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct InteractiveAttemptReceipt{
    pub(super) task_id:String,
    run_id:String,
    running_revision:u64,
    project_id:String,
    project_generation:u64,
    role:StudyAgentRole,
    binding_id:String,
    binding_revision:u64,
    #[serde(default,skip_serializing_if="Option::is_none")]
    graph:Option<PromptGraphAttemptReceipt>,
    agent_receipt_sha256:String,
    owner_review_nonce:String,
    execution:ExecutionMode,
    #[serde(default,skip_serializing_if="Option::is_none")]
    launch_seal:Option<ReviewedLaunchSeal>,
}
fn canonical_id(value:&str)->bool{
    valid_id(value)&&Uuid::parse_str(value).is_ok_and(|v|!v.is_nil())
}
fn valid_digest(value:&str)->bool{
    value.len()==64&&value.bytes().all(|b|b.is_ascii_digit()||matches!(b,b'a'..=b'f'))
}
fn fingerprint(agent:&AttemptAgentReceipt)->Result<String>{
    Ok(format!("{:x}",Sha256::digest(serde_json::to_vec(agent)?)))
}
impl InteractiveAttemptReceipt{
    fn validate(&self)->Result<()>{
        let ExecutionMode::Interactive{limits}=&self.execution else{
            anyhow::bail!("OneShot is represented by the absence of an interactive receipt")
        };
        limits.validate()?;
        ensure!(canonical_id(&self.task_id)&&canonical_id(&self.run_id)&&self.running_revision>0
            &&canonical_id(&self.project_id)&&self.project_generation>0
            &&canonical_id(&self.binding_id)&&self.binding_revision>0&&self.role!=StudyAgentRole::Coordinator
            &&canonical_id(&self.owner_review_nonce)&&self.agent_receipt_sha256.len()==64
            &&self.agent_receipt_sha256.bytes().all(|b|b.is_ascii_digit()||matches!(b,b'a'..=b'f')),
            "Invalid interactive attempt identity");
        if let Some(graph)=&self.graph{graph.validate()?;}
        if let Some(seal)=&self.launch_seal{
            ensure!(seal.pending_revision>0&&seal.pending_revision<self.running_revision
                &&Uuid::parse_str(&self.owner_review_nonce).is_ok_and(|id|id.to_string()==self.owner_review_nonce&&id.get_version_num()==4)
                &&valid_digest(&seal.setup_sha256)&&valid_digest(&seal.domain_schema_sha256)&&valid_digest(&seal.owner_rules_sha256),
                "Invalid reviewed interactive launch seal");
        }
        Ok(())
    }
    fn validate_running(&self,record:&TaskRecord)->Result<()>{
        self.validate()?;
        ensure!(record.task.id==self.task_id&&record.task.status==TaskStatus::Running
            &&record.task.active_run.as_deref()==Some(self.run_id.as_str())
            &&record.timeline.last_run.as_deref()==Some(self.run_id.as_str())
            &&record.task.revision==self.running_revision&&record.lifecycle_next==0
            &&record.claim_from_revision.is_some(),"Interactive receipt is not the exact initial running attempt");
        if let Some(seal)=&self.launch_seal{
            ensure!(record.claim_from_revision==Some(seal.pending_revision)&&record.descriptor_reviewed==seal.descriptor_reviewed,
                "Reviewed interactive original Claim or descriptor review changed");
        }
        let agent=record.timeline.last_agent.as_ref().context("Registered reviewed agent receipt required")?;
        agent.validate()?;
        let role=agent.role.as_ref().context("Interactive task requires an exact saved project role")?;
        ensure!(role.project_id==self.project_id&&role.project_generation==self.project_generation
            &&role.role==self.role&&role.binding_id==self.binding_id&&role.binding_revision==self.binding_revision
            &&agent.prompt_graph==self.graph&&fingerprint(agent)?==self.agent_receipt_sha256,
            "Interactive receipt role, graph or launch differs");
        if let Some(pin)=&record.graph_pin{
            ensure!(pin.project_id==self.project_id&&pin.project_generation==self.project_generation
                &&Some(&pin.graph)==self.graph.as_ref(),"Interactive receipt differs from saved graph pin");
        }
        Ok(())
    }
}
#[derive(Clone,Default)]
pub(super) struct InteractiveProjection{
    receipts:BTreeMap<String,InteractiveAttemptReceipt>,
    review_nonces:BTreeSet<String>,
    pub(super) owner_turns:owner_turn::OwnerTurnProjection,
}
impl InteractiveProjection{
    pub(super) fn contains(&self,run:&str)->bool{self.receipts.contains_key(run)}
}
/// The scheduler-specific, move-only authority for exactly one controlled
/// Running+mode transaction. Its only constructor is compiled for the real
/// reviewed StudyRunner fixture; no production caller can mint or pass it.
#[cfg_attr(not(test),allow(dead_code))]
pub(super) struct InteractiveLaunchAdmission{
    expected_head:Head,receipt:InteractiveAttemptReceipt,setup:litshop_plugins::acp::ReviewedTaskSetup,
}
#[cfg(test)]
impl InteractiveLaunchAdmission{
    fn authorizes(&self,seq:u64,receipt:&InteractiveAttemptReceipt)->bool{
        let bound=self.setup.task_binding();
        &self.receipt==receipt&&self.expected_head.seq.checked_add(2)==Some(seq)
            &&receipt.launch_seal.as_ref().is_some_and(|seal|seal.setup_sha256==self.setup.digest()&&seal.pending_revision==bound.task_revision)
            &&bound.project_id==receipt.project_id&&bound.project_revision==receipt.project_generation
            &&bound.task_id==receipt.task_id&&bound.run_id==receipt.run_id
    }
    pub(super) fn validate_batch(&self,head:&Head,actions:&[Action])->Result<()>{
        ensure!(&self.expected_head==head,"Reviewed interactive scheduler head changed");
        let [Action::Running{id,run,agent:Some(agent),descriptor_reviewed},Action::InteractiveAttempt{receipt}]=actions else{
            anyhow::bail!("Interactive authorization requires exactly Running+mode");
        };
        ensure!(id==&receipt.task_id&&run==&receipt.run_id&&fingerprint(agent)?==receipt.agent_receipt_sha256
            &&receipt.launch_seal.as_ref().is_some_and(|seal|seal.descriptor_reviewed==*descriptor_reviewed)
            &&self.authorizes(head.seq.checked_add(2).context("Interactive launch sequence overflow")?,receipt),
            "Interactive launch transaction differs from exact reviewed setup");
        Ok(())
    }
}
impl Projection{
    pub(super) fn apply_interactive_mode(&mut self,seq:u64,receipt:&InteractiveAttemptReceipt,current:bool,
        _launch:Option<&InteractiveLaunchAdmission>)->Result<()>{
        if current{
            // Disabled in production. The controlled host fixture exercises
            // the actual transaction only with its exact move-only setup.
            #[cfg(not(test))]
            anyhow::bail!("Interactive task launch is not enabled");
            #[cfg(test)]
            ensure!(_launch.is_some_and(|launch|launch.authorizes(seq,receipt)),"Interactive task launch is not enabled");
        }
        ensure!(seq==receipt.running_revision.checked_add(1).context("Interactive mode sequence overflow")?
            &&self.revision==receipt.running_revision
            // Check both new typed reservation and older resident identity.
            &&!self.resident_task(&receipt.task_id,true),"Interactive receipt must immediately follow ordinary Running");
        receipt.validate_running(self.attempt(&receipt.task_id,&receipt.run_id)?)?;
        ensure!(!self.interactive.receipts.contains_key(&receipt.run_id)
            &&!self.interactive.review_nonces.contains(&receipt.owner_review_nonce)
            &&self.interactive.receipts.len()<MAX_STUDY_EVENTS as usize,
            "Interactive attempt or owner review nonce already used");
        self.interactive.owner_turns.begin(&receipt.run_id)?;
        self.interactive.review_nonces.insert(receipt.owner_review_nonce.clone());
        self.interactive.receipts.insert(receipt.run_id.clone(),receipt.clone());
        Ok(())
    }
}

/// Private move-only captured scheduler commitments paired with the real
/// held Ready witness. Do not recapture these when the parked state is polled.
#[cfg(test)]
pub(crate) struct ControlledInteractiveCheckpoint{checkpoint:owner_turn::AwaitCheckpoint}
#[cfg(test)]
impl ControlledInteractiveCheckpoint{
    pub(crate) fn live_lifecycle_guard(&self,lease:std::sync::Arc<crate::ResearchSessionLease>)->litshop_plugins::acp::OwnedTurnGuard{
        let original=self.checkpoint.clone();
        std::sync::Arc::new(move||lease.lifecycle().and_then(|life|life.snapshot().ok()).is_some_and(|live|original.matches_live_lifecycle(&live)))
    }
    pub(crate) fn validate_live_lifecycle(&self,live:&crate::lifecycle_tools::LifecycleSnapshot)->Result<()>{
        ensure!(self.checkpoint.matches_live_lifecycle(live),"Actual lifecycle lease differs from captured owner checkpoint");
        Ok(())
    }
}


/// Private exact owner review and single journal transaction. No production
/// constructor or transport path. The prepared move-only token is retained
/// across the same sole writer's head CAS and cannot be deserialized.
#[cfg_attr(not(test),allow(dead_code))]
pub(crate) struct ControlledOwnerReview{
    #[cfg(test)] expected_head:Head,
    #[cfg(test)] actions:Vec<Action>,
    #[cfg(test)] proof:ControlledOwnerProof,
    #[cfg(test)] owner_lifetime:Option<ControlledOwnerLifetime>,
}
#[cfg(test)]
enum ControlledOwnerProof{
    Prepared(litshop_plugins::acp_sessions::ControlledPreparedOwnerInput),
    Settlement(ControlledPendingSettlement,Option<litshop_plugins::acp_sessions::ControlledWriterReceipt>),
    Final(litshop_plugins::acp_sessions::ControlledCompletedTurn),
}
/// Native-only test presentation. Scope/nonce/digest remain host binding
/// metadata, not a provider message or an arbitrary serialized capability.
#[cfg(test)]
pub(crate) struct ControlledOwnerReviewView{
    task_id:String,run_id:String,schedule_revision:u64,
    request_id:String,review_sha256:String,safe_input:String,
    // Host-local handle, never part of a renderer or model payload.
    owner_lifetime:ControlledOwnerLifetime,
}
#[cfg(test)]
impl ControlledOwnerReviewView{
    pub(crate) fn task_id(&self)->&str{&self.task_id}
    pub(crate) fn run_id(&self)->&str{&self.run_id}
    pub(crate) fn schedule_revision(&self)->u64{self.schedule_revision}
    pub(crate) fn request_id(&self)->&str{&self.request_id}
    pub(crate) fn review_sha256(&self)->&str{&self.review_sha256}
    pub(crate) fn safe_input(&self)->&str{&self.safe_input}
    pub(crate) fn owner_lifetime(&self)->ControlledOwnerLifetime{self.owner_lifetime.clone()}
}
/// One-way owner lifetime, retained by the native view and its consumed
/// decision. No reactivation setter on a revoked token; a new review cannot
/// reuse the old token as authority.
#[cfg(test)]
#[derive(Clone)]
pub(crate) struct ControlledOwnerLifetime(std::sync::Arc<std::sync::atomic::AtomicBool>);
#[cfg(test)]
impl ControlledOwnerLifetime{
    pub(crate) fn new()->Self{Self(std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true)))}
    pub(crate) fn revoke(&self){self.0.store(false,std::sync::atomic::Ordering::Release);}
    pub(crate) fn live(&self)->bool{self.0.load(std::sync::atomic::Ordering::Acquire)}
    fn same(&self,other:&Self)->bool{std::sync::Arc::ptr_eq(&self.0,&other.0)}
}
/// The actual native response must carry the exact review identity and the
/// same revocable owner lifetime through CAS and the real worker release.
/// No Clone/serde, no approval reconstructed from a journal or raw boolean.
#[cfg(test)]
pub(crate) struct ControlledOwnerDecision{
    request_id:String,review_sha256:String,approved:bool,
    owner_live:ControlledOwnerLifetime,
}
#[cfg(test)]
impl ControlledOwnerDecision{
    pub(crate) fn from_native_response(request_id:String,review_sha256:String,approved:bool,
        owner_live:ControlledOwnerLifetime)->Self{
        Self{request_id,review_sha256,approved,owner_live}
    }
    fn live(&self)->bool{self.owner_live.live()}
}
#[cfg(test)]
impl ControlledOwnerReview{
    fn prepared(&self)->Result<&litshop_plugins::acp_sessions::ControlledPreparedOwnerInput>{
        match &self.proof{ControlledOwnerProof::Prepared(input)=>Ok(input),_=>anyhow::bail!("Not a prepared input review")}
    }
    pub(crate) fn request_id(&self)->&str{self.prepared().expect("prepared owner input review").request_id()}
    fn review_digest(&self)->Result<String>{
        let input=self.prepared()?;
        let safe=input.reviewed_safe_owner_input();
        ensure!(format!("{:x}",Sha256::digest(safe.as_bytes()))==input.owner_input_sha256(),"Prepared safe owner input differs");
        Ok(format!("{:x}",Sha256::digest(serde_json::to_vec(&("litshop.controlled-owner-review.v1",
            self.expected_head.seq,&self.expected_head.digest,self.expected_head.bytes,&self.actions,safe))?)))
    }
    pub(crate) fn native_review_view(&self,guard:&litshop_plugins::execution_result_guard::ResultGuard)->Result<ControlledOwnerReviewView>{
        let input=self.prepared()?;
        let [Action::InteractiveOwnerTurn{task,run,..},_,_]=self.actions.as_slice() else{anyhow::bail!("Exact owner review batch unavailable")};
        let safe=input.reviewed_safe_owner_input();
        guard.check_bytes(safe.as_bytes())?;
        let lifetime=self.owner_lifetime.as_ref().context("Prepared native owner lifetime missing")?;
        ensure!(lifetime.live(),"Native owner review retired");
        Ok(ControlledOwnerReviewView{task_id:task.clone(),run_id:run.clone(),schedule_revision:self.expected_head.seq,
            request_id:input.request_id().into(),review_sha256:self.review_digest()?,safe_input:safe.into(),owner_lifetime:lifetime.clone()})
    }
    /// Verify the actual owner cancellation identity without consuming the
    /// stored review. A wrong ID/digest/lifetime must leave it available
    /// to its genuine owner. A previously retired owner can still abandon,
    /// but can never subsequently approve this same review.
    pub(crate) fn validate_decline(&self,id:&str,run:&str,decision:&ControlledOwnerDecision)->Result<()>{
        let [Action::InteractiveOwnerTurn{task,run:bound,..},_,_]=self.actions.as_slice()else{anyhow::bail!("No prepared owner review")};
        ensure!(task==id&&bound==run&&!decision.approved&&decision.request_id==self.request_id()
            &&decision.review_sha256==self.review_digest()?&&self.owner_lifetime.as_ref().is_some_and(|l|l.same(&decision.owner_live)),
            "Owner decline differs from prepared review");
        Ok(())
    }
    pub(crate) fn retire_owner_review(&self){
        if let Some(owner)=self.owner_lifetime.as_ref(){owner.revoke();}
    }
    fn authorizes(&self,seq:u64,task:&str,run:&str,event:&OwnerTurnEvent)->bool{
        seq.checked_sub(self.expected_head.seq).and_then(|n|n.checked_sub(1)).and_then(|n|self.actions.get(n as usize))
            ==Some(&Action::InteractiveOwnerTurn{task:task.into(),run:run.into(),operation:event.clone()})
    }
    pub(super) fn validate_batch(&self,head:&Head,actions:&[Action])->Result<()>{
        ensure!(&self.expected_head==head&&self.actions==actions,"Reviewed owner input cursor or batch changed");
        if let ControlledOwnerProof::Settlement(pending,receipt)=&self.proof{
            ensure!(actions==[pending.action(receipt.as_ref())?],"Exact consumed owner intent settlement changed");
            return Ok(())
        }
        if let ControlledOwnerProof::Final(proof)=&self.proof{
            let [Action::InteractiveOwnerTurn{task,run,operation:OwnerTurnEvent::FinalCompleted{receipt,..}},
                Action::Finish{id,run:finish_run,status:TaskStatus::Succeeded,output}]=actions else{anyhow::bail!("Final completion requires exact receipt plus Finish")};
            ensure!(task==id&&run==finish_run&&run==proof.local_id()&&receipt.actor.run_id==*run
                &&receipt.transcript_sha256==proof.final_transcript_sha256()&&receipt.logical_id==proof.terminal().key.logical_id
                &&receipt.output_sha256==format!("{:x}",Sha256::digest(output.as_bytes())),"Exact controlled final batch changed");
            return Ok(())
        }
        let input=self.prepared()?;
        ensure!(actions.len()==3,"Expected one reviewed owner input triplet");
        let [Action::InteractiveOwnerTurn{task,run,operation:OwnerTurnEvent::AwaitingCheckpoint{receipt}},
            Action::InteractiveOwnerTurn{task:claim_task,run:claim_run,operation:OwnerTurnEvent::Claim{expected:claim_expected,claim}},
            Action::InteractiveOwnerTurn{task:intent_task,run:intent_run,operation:OwnerTurnEvent::Intent{expected:intent_expected,request_id,bound_wire_sha256}}]=actions else{
            anyhow::bail!("Owner input requires exactly checkpoint+claim+intent")
        };
        ensure!(task==&receipt.actor.task_id&&run==&receipt.actor.run_id&&claim_task==task&&claim_run==run&&intent_task==task&&intent_run==run
            &&head.seq.checked_add(1)==Some(*claim_expected)&&head.seq.checked_add(2)==Some(*intent_expected)
            &&claim.request_id==input.request_id()&&claim.next_logical_id==input.logical_id()
            &&claim.owner_input_sha256==input.owner_input_sha256()&&claim.bound_wire_sha256==input.bound_wire_sha256()
            &&request_id==&claim.request_id&&bound_wire_sha256==&claim.bound_wire_sha256,
            "Reviewed owner input transaction differs from its prepared actor or wire");
        Ok(())
    }
}
/// Actual durable intent from the existing sole writer. No mailbox or
/// provider request has been issued. Dropping this token never retries.
#[cfg(test)]
pub(crate) struct ControlledCommittedOwnerIntent{
    input:litshop_plugins::acp_sessions::ControlledPreparedOwnerInput,intent_sequence:u64,
    owner_live:ControlledOwnerLifetime,
}
#[cfg(test)]
impl ControlledCommittedOwnerIntent{
    pub(crate) fn request_id(&self)->&str{self.input.request_id()}
    pub(crate) fn intent_sequence(&self)->u64{self.intent_sequence}
}

/// The exact durable intent is split only once into the prepared message
/// and a private settlement token. A missing writer receipt stays uncertain.
#[cfg(test)]
pub(crate) struct ControlledPendingSettlement{
    checkpoint:owner_turn::AwaitCheckpoint,claim:owner_turn::OwnerClaim,sequence:u64,
}
#[cfg(test)]
impl ControlledPendingSettlement{
    fn action(&self,receipt:Option<&litshop_plugins::acp_sessions::ControlledWriterReceipt>)->Result<Action>{
        let actor=&self.checkpoint.actor;
        let operation=match receipt{
            Some(receipt)=>{
                ensure!(receipt.local_id()==actor.run_id&&receipt.epoch()==actor.session_epoch
                    &&receipt.request_id()==self.claim.request_id&&receipt.logical_id()==self.claim.next_logical_id
                    &&receipt.bound_wire_sha256()==self.claim.bound_wire_sha256
                    &&Some(receipt.physical_turn())==self.checkpoint.final_physical_turn.checked_add(1)
                    &&Some(receipt.started_count())==self.checkpoint.started_count.checked_add(1),
                    "Actual writer observation differs from consumed intent");
                OwnerTurnEvent::HostAdmitted{expected:self.sequence,receipt:owner_turn::HostAdmitted{
                    actor:actor.clone(),request_id:self.claim.request_id.clone(),logical_id:self.claim.next_logical_id.clone(),
                    physical_turn:receipt.physical_turn(),started_count:receipt.started_count(),bound_wire_sha256:self.claim.bound_wire_sha256.clone()}}
            }
            None=>OwnerTurnEvent::Uncertain{expected:self.sequence,request_id:self.claim.request_id.clone()},
        };
        Ok(Action::InteractiveOwnerTurn{task:actor.task_id.clone(),run:actor.run_id.clone(),operation})
    }
}

/// Ephemeral test-only sole-writer fence. An actual consumed durable
/// intent creates it; replay cannot reconstruct it. The move-only observer
/// is held separately by the same scheduler's exact owned active run.
#[cfg(test)]
pub(super) struct ControlledScopeReservation{
    checkpoint:owner_turn::AwaitCheckpoint,claim:owner_turn::OwnerClaim,sequence:u64,
}
#[cfg(test)]
impl ControlledScopeReservation{
    pub(super) fn validate_scope(&self,state:&Projection)->Result<()>{
        let actor=&self.checkpoint.actor;
        let row=state.interactive.owner_turns.rows.get(&actor.run_id).context("Reserved owner intent unavailable")?;
        ensure!(row.sequence==self.sequence&&row.retired.is_none()&&row.checkpoint==self.checkpoint
            &&matches!(&row.state,owner_turn::OwnerTurnState::Intent{claim} if claim==&self.claim),
            "Reserved owner intent changed before writer settlement");
        let mode=state.interactive.receipts.get(&actor.run_id).context("Reserved interactive mode unavailable")?;
        let record=state.attempt(&actor.task_id,&actor.run_id)?;
        let prefix=state.interactive.owner_turns.prefix(&actor.run_id).context("Reserved lifecycle unavailable")?;
        let (checklist,dependencies)=state.interactive_scope_commitments(&actor.task_id,&actor.run_id)?;
        self.checkpoint.validate_reserved_scope(mode,record,prefix,&checklist,&dependencies)
    }
    pub(super) fn is_settlement(&self,action:&Action,has_owner_admission:bool)->bool{
        if !has_owner_admission{return false;}
        let Action::InteractiveOwnerTurn{task,run,operation}=action else{return false};
        if task!=&self.checkpoint.actor.task_id||run!=&self.checkpoint.actor.run_id{return false;}
        match operation{
            OwnerTurnEvent::HostAdmitted{expected,receipt}=>*expected==self.sequence&&receipt.request_id==self.claim.request_id,
            OwnerTurnEvent::Uncertain{expected,request_id}=>*expected==self.sequence&&request_id==&self.claim.request_id,
            _=>false,
        }
    }
}

#[cfg(test)]
impl StudyStore{
    pub(crate) fn controlled_owner_reserved(&self,run:&str)->bool{self.controlled_owner_reservations.contains_key(run)}
    /// Test-only sole-owner route, after the genuine approved StudyRunner
    /// role/lifecycle/grant and exact setup builder. Returns the same setup
    /// only after the existing journal transaction succeeds. The fixture
    /// drops it and records Interrupted; no incomplete session is launched.
    pub(crate) fn commit_reviewed_interactive_launch_fixture(&mut self,id:&str,run:&str,agent:AttemptAgentReceipt,
        descriptor_reviewed:bool,setup:litshop_plugins::acp::ReviewedTaskSetup,owner_review_nonce:String,
        owner_rules:&crate::owner_rule_policy::FrozenOwnerRules,definitions:&[Value],
        guard:&litshop_plugins::execution_result_guard::ResultGuard,authorize:&dyn Fn()->bool)->Result<litshop_plugins::acp::ReviewedTaskSetup>{
        self.healthy()?;
        agent.validate()?;
        let record=self.state.attempt(id,run)?;
        let bound=setup.task_binding();
        let role=agent.role.as_ref().context("Exact reviewed child role required")?;
        ensure!(record.task.status==TaskStatus::Claimed&&record.claim_from_revision==Some(bound.task_revision)
            &&bound.task_id==id&&bound.run_id==run&&bound.project_id==role.project_id&&bound.project_revision==role.project_generation
            &&role.role!=StudyAgentRole::Coordinator&&!self.state.resident_task(id,true),"Reviewed interactive Claim or setup scope changed");
        ensure!(definitions.iter().any(|d|d["name"]=="complete")&&definitions.len()<=64,
            "Reviewed interactive completion catalogue missing");
        let encoded=serde_json::to_vec(definitions)?;
        ensure!(encoded.len()<=128*1024,"Interactive reviewed domain schema exceeds budget");
        let domain_schema=serde_json::to_value(definitions)?;
        guard.check_json(&domain_schema)?;
        let owner_rules_sha256=owner_rules.launch_commitment()?;
        let receipt=InteractiveAttemptReceipt{task_id:id.into(),run_id:run.into(),running_revision:self.head.seq.checked_add(1).context("Running revision overflow")?,
            project_id:role.project_id.clone(),project_generation:role.project_generation,role:role.role,binding_id:role.binding_id.clone(),
            binding_revision:role.binding_revision,graph:agent.prompt_graph.clone(),agent_receipt_sha256:fingerprint(&agent)?,
            owner_review_nonce,execution:ExecutionMode::Interactive{limits:InteractiveLimits{max_logical_inputs:2,
                max_provider_rounds:litshop_plugins::acp_sessions::CONTROLLED_MAX_ROUNDS,max_tool_calls:litshop_plugins::acp_sessions::CONTROLLED_MAX_CALLS,max_bytes:litshop_plugins::acp_sessions::CONTROLLED_MAX_BYTES,max_lifetime_ms:60_000}},
            launch_seal:Some(ReviewedLaunchSeal{pending_revision:bound.task_revision,setup_sha256:setup.digest().into(),
                domain_schema_sha256:format!("{:x}",Sha256::digest(encoded)),owner_rules_sha256,descriptor_reviewed})};
        receipt.validate()?;
        let launch=InteractiveLaunchAdmission{expected_head:self.head.clone(),receipt:receipt.clone(),setup};
        let actions=vec![Action::Running{id:id.into(),run:run.into(),agent:Some(agent),descriptor_reviewed},
            Action::InteractiveAttempt{receipt}];

        // Negative guard in the controlled proof: even the exact serialized
        // proposed events cannot enter the ordinary current append.
        let before=self.head.clone();
        ensure!(self.append(actions.clone()).is_err()&&self.head==before,"Generic current append must deny reviewed interactive mode");
        let mut stale_head=before.clone();stale_head.seq=stale_head.seq.saturating_sub(1);
        ensure!(launch.validate_batch(&stale_head,&actions).is_err(),"Interactive permit accepted stale journal head");
        let mut changed=actions.clone();
        if let Action::InteractiveAttempt{receipt}=&mut changed[1]{
            receipt.launch_seal.as_mut().expect("reviewed launch seal").setup_sha256="0".repeat(64);
        }
        ensure!(launch.validate_batch(&before,&changed).is_err(),"Interactive permit accepted different setup");
        self.append_guarded_with_launch(actions,&||authorize()&&owner_rules.validate_for_launch(guard).is_ok()
            &&guard.check_json(&domain_schema).is_ok()&&launch.setup.revalidate(guard).is_ok(),Some(&launch))?;
        Ok(launch.setup)
    }
    /// Exact durable fresh Running+mode receipt must bind the same original
    /// owned setup before the controlled worker can launch.
    pub(crate) fn controlled_interactive_launch_lifetime(&self,id:&str,run:&str,
        setup:&litshop_plugins::acp::ReviewedTaskSetup)->Result<std::time::Duration>{
        self.healthy()?;
        let mode=self.state.interactive.receipts.get(run).context("Interactive mode was not durably recorded")?;
        let record=self.state.attempt(id,run)?;
        mode.validate_running(record)?;
        let seal=mode.launch_seal.as_ref().context("Reviewed interactive setup seal missing")?;
        let binding=setup.task_binding();
        ensure!(mode.task_id==id&&mode.run_id==run&&setup.digest()==seal.setup_sha256&&binding.task_revision==seal.pending_revision
            &&binding.project_id==mode.project_id&&binding.project_revision==mode.project_generation
            &&binding.task_id==id&&binding.run_id==run,"Owned setup differs from committed interactive mode");
        let ExecutionMode::Interactive{limits}=&mode.execution else{anyhow::bail!("Interactive launch mode missing")};
        Ok(std::time::Duration::from_millis(limits.max_lifetime_ms))
    }
    /// Validate the real move-only first logical Ready witness against
    /// durable current mode/role/setup, actual Claim source revision and
    /// lifecycle/dependency/checklist. No current owner-turn action
    /// authoring yet; this is a controlled parked actor proof only.
    pub(crate) fn capture_controlled_interactive_ready(&self,id:&str,run:&str,
        ready:&litshop_plugins::acp_sessions::ControlledInteractiveReady)->Result<ControlledInteractiveCheckpoint>{
        self.healthy()?;
        let mode=self.state.interactive.receipts.get(run).context("Interactive mode missing")?;
        let record=self.state.attempt(id,run)?;
        let seal=mode.launch_seal.as_ref().context("Reviewed interactive setup seal missing")?;
        ensure!(ready.setup_sha256()==seal.setup_sha256&&mode.task_id==id&&mode.run_id==run
            &&!self.state.resident_task(id,true),"Actual Ready differs from durable reviewed actor");
        let prefix=self.state.interactive.owner_turns.prefix(run).context("Missing actual lifecycle commitment")?;
        let (checklist_sha256,dependency_fence_sha256)=self.state.interactive_scope_commitments(id,run)?;
        let terminal=ready.terminal();let binding=ready.binding();
        let checkpoint=owner_turn::AwaitCheckpoint{
            actor:owner_turn::Actor{project_id:mode.project_id.clone(),generation:mode.project_generation,
                task_id:id.into(),run_id:run.into(),task_revision:record.task.revision,mode_sha256:owner_turn::mode_fingerprint(mode)?,
                session_epoch:terminal.key.session_epoch.clone(),remote_sha256:ready.remote_sha256().into(),config_revision:binding.config_revision},
            completed_logical_id:terminal.key.logical_id.clone(),
            first_physical_turn:terminal.initial_turn.context("Missing actual first physical turn")?,
            final_physical_turn:terminal.final_turn.context("Missing actual final physical turn")?,
            started_count:ready.started_count(),provider_rounds:terminal.provider_rounds,tool_calls:terminal.admitted_tool_calls,
            bounded_bytes:terminal.bounded_bytes,transcript_prefix_sha256:ready.transcript_prefix_sha256().into(),
            lifecycle_count:prefix.count,lifecycle_prefix_sha256:prefix.sha256.clone(),checklist_sha256,dependency_fence_sha256,
        };
        let frozen=ControlledInteractiveCheckpoint{checkpoint};
        self.validate_controlled_interactive_ready(id,run,ready,&frozen)?;
        Ok(frozen)
    }
    pub(crate) fn validate_controlled_interactive_ready(&self,id:&str,run:&str,
        ready:&litshop_plugins::acp_sessions::ControlledInteractiveReady,frozen:&ControlledInteractiveCheckpoint)->Result<()>{
        self.healthy()?;
        let mode=self.state.interactive.receipts.get(run).context("Interactive mode missing")?;
        let record=self.state.attempt(id,run)?;
        let seal=mode.launch_seal.as_ref().context("Reviewed interactive setup seal missing")?;
        let checkpoint=&frozen.checkpoint;
        ensure!(ready.setup_sha256()==seal.setup_sha256&&mode.task_id==id&&mode.run_id==run
            &&!self.state.resident_task(id,true)&&checkpoint.transcript_prefix_sha256==ready.transcript_prefix_sha256()
            &&checkpoint.actor.remote_sha256==ready.remote_sha256()&&checkpoint.started_count==ready.started_count(),
            "Actual parked witness differs from captured checkpoint");
        let prefix=self.state.interactive.owner_turns.prefix(run).context("Missing actual lifecycle commitment")?;
        let (checklist_sha256,dependency_fence_sha256)=self.state.interactive_scope_commitments(id,run)?;
        // Crucially use the original captured checkpoint, not a newly
        // synthesized one from changed lifecycle/checklist/dependency state.
        checkpoint.validate_ready_identity(mode,record,ready.binding(),ready.terminal(),prefix,&checklist_sha256,&dependency_fence_sha256)
    }
    /// Freeze current sole writer head, original captured checkpoint and
    /// actual reserved input. No journal event on review alone.
    pub(crate) fn review_controlled_owner_input_fixture(&self,id:&str,run:&str,ready:&litshop_plugins::acp_sessions::ControlledInteractiveReady,
        frozen:&ControlledInteractiveCheckpoint,input:litshop_plugins::acp_sessions::ControlledPreparedOwnerInput)->Result<ControlledOwnerReview>{
        self.validate_controlled_interactive_ready(id,run,ready,frozen)?;
        ensure!(!self.state.interactive.owner_turns.rows.contains_key(run),"Owner Ready window already consumed");
        let mode=self.state.interactive.receipts.get(run).context("Interactive mode missing")?;
        let ExecutionMode::Interactive{limits}=&mode.execution else{anyhow::bail!("Interactive limits missing")};
        ensure!(frozen.checkpoint.provider_rounds<limits.max_provider_rounds
            &&frozen.checkpoint.bounded_bytes.checked_add(input.bound_bytes() as u64).is_some_and(|n|n<=limits.max_bytes),
            "Prepared owner input exceeds remaining attempt budget");
        let claim=owner_turn::OwnerClaim{request_id:input.request_id().into(),next_logical_id:input.logical_id().into(),
            owner_input_sha256:input.owner_input_sha256().into(),bound_wire_sha256:input.bound_wire_sha256().into()};
        let action=|operation|Action::InteractiveOwnerTurn{task:id.into(),run:run.into(),operation};
        let actions=vec![action(OwnerTurnEvent::AwaitingCheckpoint{receipt:frozen.checkpoint.clone()}),
            action(OwnerTurnEvent::Claim{expected:self.head.seq.checked_add(1).context("Owner checkpoint sequence overflow")?,claim:claim.clone()}),
            action(OwnerTurnEvent::Intent{expected:self.head.seq.checked_add(2).context("Owner claim sequence overflow")?,
                request_id:claim.request_id,bound_wire_sha256:claim.bound_wire_sha256})];
        let review=ControlledOwnerReview{expected_head:self.head.clone(),actions,proof:ControlledOwnerProof::Prepared(input),owner_lifetime:Some(ControlledOwnerLifetime::new())};
        review.validate_batch(&self.head,&review.actions)?;
        Ok(review)
    }
    /// Exact pre-Intent abandonment cannot modify the schedule, resurrect
    /// an owned claim, or mint a fresh authority. The original reviewed
    /// head may have advanced through unrelated rows; the *scope* and
    /// absence of any owner-turn journal row must still be exact.
    pub(crate) fn abandon_controlled_owner_review_fixture(&self,id:&str,run:&str,ready:&litshop_plugins::acp_sessions::ControlledInteractiveReady,
        frozen:&ControlledInteractiveCheckpoint,review:ControlledOwnerReview,decision:ControlledOwnerDecision)
        ->Result<litshop_plugins::acp_sessions::ControlledPreparedOwnerInput>{
        review.validate_decline(id,run,&decision)?;
        review.retire_owner_review();
        self.validate_controlled_interactive_ready(id,run,ready,frozen)?;
        ensure!(!self.state.interactive.owner_turns.rows.contains_key(run)&&!self.controlled_owner_reservations.contains_key(run),
            "Durable owner intention cannot be abandoned");
        review.validate_batch(&review.expected_head,&review.actions)?;
        let ControlledOwnerProof::Prepared(input)=review.proof else{anyhow::bail!("Original prepared owner input unavailable")};
        Ok(input)
    }

    /// Consume an actual private review and commit the three adjacent events
    /// atomically with the existing scheduler head CAS. Revalidation callback
    /// checks exact live worker, immutable archive, disclosure and role/lease
    /// *without* holding the SessionManager State lock. Generic append cannot
    /// publish these events. Returned evidence is not permission to replay.
    pub(crate) fn commit_controlled_owner_input_fixture(&mut self,review:ControlledOwnerReview,decision:ControlledOwnerDecision,
        current:&dyn Fn(&litshop_plugins::acp_sessions::ControlledPreparedOwnerInput)->bool)->Result<ControlledCommittedOwnerIntent>{
        ensure!(decision.approved&&decision.live()&&decision.request_id==review.request_id()
            &&decision.review_sha256==review.review_digest()?&&review.owner_lifetime.as_ref().is_some_and(|l|l.same(&decision.owner_live)),
            "Owner continuation review declined, revoked or changed");
        review.validate_batch(&self.head,&review.actions)?;
        let actions=review.actions.clone();
        let input=review.prepared()?;
        self.append_guarded_with_interactive_admissions(actions,&||decision.live()&&current(input)&&decision.live(),None,Some(&review))?;
        let ControlledOwnerProof::Prepared(input)=review.proof else{unreachable!()};
        Ok(ControlledCommittedOwnerIntent{input,intent_sequence:self.head.seq,owner_live:decision.owner_live})
    }

    /// Before queue admission verify exact committed intent under the sole
    /// writer. This first consumption still requires the original head.
    /// Subsequent observer settlement may interleave unrelated rows only.
    pub(crate) fn consume_controlled_owner_intent(&mut self,id:&str,run:&str,intent:ControlledCommittedOwnerIntent)
        ->Result<(litshop_plugins::acp_sessions::ControlledPreparedOwnerInput,ControlledPendingSettlement,ControlledOwnerLifetime)>{
        self.healthy()?;
        let row=self.state.interactive.owner_turns.rows.get(run).context("Missing committed owner intent")?;
        let owner_turn::OwnerTurnState::Intent{claim}=&row.state else{anyhow::bail!("Owner intent already settled")};
        ensure!(self.head.seq==intent.intent_sequence&&row.sequence==intent.intent_sequence&&row.retired.is_none()
            &&row.checkpoint.actor.task_id==id&&row.checkpoint.actor.run_id==run
            &&claim.request_id==intent.input.request_id()&&claim.next_logical_id==intent.input.logical_id()
            &&claim.owner_input_sha256==intent.input.owner_input_sha256()&&claim.bound_wire_sha256==intent.input.bound_wire_sha256(),
            "Exact current committed owner intent changed");
        ensure!(!self.controlled_owner_reservations.contains_key(run),"Owner writer reservation already exists");
        let pending=ControlledPendingSettlement{checkpoint:row.checkpoint.clone(),claim:claim.clone(),sequence:row.sequence};
        let reservation=ControlledScopeReservation{checkpoint:pending.checkpoint.clone(),claim:pending.claim.clone(),sequence:pending.sequence};
        reservation.validate_scope(&self.state)?;
        self.controlled_owner_reservations.insert(run.into(),reservation);
        Ok((intent.input,pending,intent.owner_live))
    }
    pub(crate) fn settle_controlled_owner_intent(&mut self,pending:ControlledPendingSettlement,
        receipt:Option<litshop_plugins::acp_sessions::ControlledWriterReceipt>,owner:&ControlledOwnerLifetime)->Result<bool>{
        self.healthy()?;
        // The private token remains tied to EXACT original intent row,
        // not an unrelated sibling's later global head. The new append
        // still uses current verified head CAS; never restamp a review.
        let row=self.state.interactive.owner_turns.rows.get(&pending.checkpoint.actor.run_id).context("Consumed owner intent disappeared")?;
        ensure!(self.head.seq>=pending.sequence&&row.sequence==pending.sequence&&row.retired.is_none()
            &&row.checkpoint==pending.checkpoint
            &&matches!(&row.state,owner_turn::OwnerTurnState::Intent{claim} if claim==&pending.claim),
            "Exact consumed owner intent changed");
        let run=pending.checkpoint.actor.run_id.clone();
        let reservation=self.controlled_owner_reservations.get(&run).context("Actual consumed owner reservation unavailable")?;
        ensure!(reservation.sequence==pending.sequence&&reservation.checkpoint==pending.checkpoint&&reservation.claim==pending.claim,
            "Owner settlement differs from private reservation");
        let receipt=if owner.live()&&reservation.validate_scope(&self.state).is_ok(){receipt}else{None};
        let positive=receipt.is_some();
        let action=pending.action(receipt.as_ref())?;
        let before=self.head.clone();
        let review=ControlledOwnerReview{expected_head:before.clone(),actions:vec![action.clone()],
            proof:ControlledOwnerProof::Settlement(pending,receipt),owner_lifetime:None};
        let result=self.append_guarded_with_interactive_admissions(vec![action],&||!positive||owner.live(),None,Some(&review));
        if result.is_err()&&positive&&!owner.live()&&self.head==before&&self.healthy().is_ok(){
            // Revocation with a known rollback/exact unchanged head can
            // record no-authority uncertainty, never repeat writer delivery.
            // An uncertain I/O commit faults the Store and is NOT retried.
            let ControlledOwnerProof::Settlement(pending,_)=review.proof else{unreachable!()};
            let action=pending.action(None)?;
            let retired=ControlledOwnerReview{expected_head:before,actions:vec![action.clone()],
                proof:ControlledOwnerProof::Settlement(pending,None),owner_lifetime:None};
            self.append_guarded_with_interactive_admissions(vec![action],&||true,None,Some(&retired))?;
            self.controlled_owner_reservations.remove(&run);
            return Ok(false);
        }
        result?;
        self.controlled_owner_reservations.remove(&run);
        Ok(positive)
    }


    /// Actual completed logical turn, exact lifecycle report already
    /// persisted and actual owned worker joined by StudyRunner. Publish
    /// the proof and Finish in the same original scheduler transaction.
    pub(crate) fn finish_controlled_owner_completion(&mut self,id:&str,run:&str,proof:litshop_plugins::acp_sessions::ControlledCompletedTurn,
        report:&litshop_plugins::lifecycle_wire::CompletionReport,output:&str,guard:&dyn Fn()->bool)->Result<bool>{
        use litshop_plugins::agent_loop::TerminalReason;
        self.healthy()?;
        let row=self.state.interactive.owner_turns.rows.get(run).context("Controlled owner admission missing")?;
        let owner_turn::OwnerTurnState::HostAdmitted{claim,receipt:admission}=&row.state else{anyhow::bail!("Controlled owner delivery unverified")};
        let mode=self.state.interactive.receipts.get(run).context("Controlled mode missing")?;
        let seal=mode.launch_seal.as_ref().context("Controlled reviewed setup missing")?;
        let t=proof.terminal();
        let first=proof.first_terminal();
        let actor=&row.checkpoint.actor;
        let output_sha256=format!("{:x}",Sha256::digest(output.as_bytes()));
        ensure!(row.retired.is_none()&&row.final_completion.is_none()&&id==actor.task_id&&run==actor.run_id&&proof.local_id()==run
            &&proof.setup_sha256()==seal.setup_sha256&&proof.transcript_prefix_sha256()==row.checkpoint.transcript_prefix_sha256
            &&proof.remote_sha256()==actor.remote_sha256&&proof.config_revision()==actor.config_revision
            &&first.key.logical_id==row.checkpoint.completed_logical_id&&first.key.session_epoch==actor.session_epoch
            &&first.final_turn==Some(row.checkpoint.final_physical_turn)&&first.provider_rounds==row.checkpoint.provider_rounds
            &&first.admitted_tool_calls==row.checkpoint.tool_calls&&first.bounded_bytes==row.checkpoint.bounded_bytes
            &&t.reason==TerminalReason::Completed&&t.provider_end_turn_verified&&t.key.session_epoch==actor.session_epoch
            &&t.key.logical_id==claim.next_logical_id&&t.initial_turn==Some(admission.physical_turn)
            &&t.lifecycle_report==Some(report.outcome.clone())&&report.claimed_ready()&&report.report==output
            &&proof.native_output_sha256().is_none_or(|v|v==output_sha256),
            "Actual controlled final terminal, report or original actor changed");
        let receipt=owner_turn::FinalCompletion{actor:actor.clone(),logical_id:t.key.logical_id.clone(),
            initial_turn:t.initial_turn.context("Missing actual initial physical turn")?,final_turn:t.final_turn.context("Missing actual final physical turn")?,
            provider_rounds:t.provider_rounds,tool_calls:t.admitted_tool_calls,bounded_bytes:t.bounded_bytes,
            transcript_sha256:proof.final_transcript_sha256().into(),report_sha256:format!("{:x}",Sha256::digest(serde_json::to_vec(report)?)),
            output_sha256};
        let actions=vec![Action::InteractiveOwnerTurn{task:id.into(),run:run.into(),operation:OwnerTurnEvent::FinalCompleted{expected:row.sequence,receipt}},
            Action::Finish{id:id.into(),run:run.into(),status:TaskStatus::Succeeded,output:output.into()}];
        let review=ControlledOwnerReview{expected_head:self.head.clone(),actions:actions.clone(),proof:ControlledOwnerProof::Final(proof),owner_lifetime:None};
        let denied=std::cell::Cell::new(false);
        let current=||{let valid=guard();if !valid{denied.set(true);}valid};
        match self.append_guarded_with_interactive_admissions(actions,&current,None,Some(&review)){
            Ok(())=>Ok(true),Err(_) if denied.get()=>{self.healthy()?;Ok(false)},Err(e)=>Err(e)
        }
    }

    /// Controlled actual fixture inspection only. Verify reopened history
    /// still identifies the exact unsent/possibly admitted request as
    /// uncertainty after the existing real worker reaper retired the mode.
    pub(crate) fn assert_controlled_owner_intent_retired_fixture(&mut self,run:&str,request:&str,sequence:u64)->Result<()>{
        let row=self.state.interactive.owner_turns.rows.get(run).context("Missing recorded owner intent")?;
        let owner_turn::OwnerTurnState::Intent{claim}=&row.state else{anyhow::bail!("Unexpected owner intent state")};
        ensure!(row.sequence==sequence&&claim.request_id==request&&matches!(&row.retired,Some((_,owner_turn::Retired::UncertainAdmission))),
            "Retired owner intent no longer exact uncertainty");
        let historical=Action::InteractiveOwnerTurn{task:row.checkpoint.actor.task_id.clone(),run:run.into(),operation:OwnerTurnEvent::Intent{
            expected:sequence-1,request_id:request.into(),bound_wire_sha256:claim.bound_wire_sha256.clone()}};
        let before=self.head.clone();
        ensure!(self.append(vec![historical]).is_err()&&self.head==before,"Durable owner intent cannot replay");
        Ok(())
    }
    pub(crate) fn assert_interactive_launch_fixture_replay_denied(&mut self,run:&str)->Result<()>{
        let receipt=self.state.interactive.receipts.get(run).context("Missing reviewed interactive receipt")?.clone();
        let before=self.head.clone();
        ensure!(receipt.launch_seal.is_some()&&self.append(vec![Action::InteractiveAttempt{receipt}]).is_err()
            &&self.head==before,"Recorded setup receipt cannot be reused as current admission");
        Ok(())
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    fn spec()->TaskSpec{TaskSpec{title:"Controlled fixture".into(),prompt:"Review evidence".into(),dependencies:vec![],parent_id:None,prompt_config:None}}
    fn agent()->AttemptAgentReceipt{
        AttemptAgentReceipt{profile_id:"fixture-profile".into(),profile_revision:2,profile_name:"Reviewed fixture".into(),
            executable_sha256:"a".repeat(64),prompt_sha256:"b".repeat(64),
            role:Some(AttemptRoleReceipt{project_id:new_id(),project_generation:4,binding_id:new_id(),binding_revision:3,
                role:StudyAgentRole::Executor,name:"Executor".into()}),
            prompt_graph:Some(PromptGraphAttemptReceipt{revision:1,graph_digest:"c".repeat(64),task_config_digest:"d".repeat(64)})}
    }
    fn receipt(store:&StudyStore,id:&str,run:&str)->Result<InteractiveAttemptReceipt>{
        let record=store.state.attempt(id,run)?;
        let agent=record.timeline.last_agent.as_ref().context("Agent receipt missing")?;
        let role=agent.role.as_ref().context("Role receipt missing")?;
        Ok(InteractiveAttemptReceipt{task_id:id.into(),run_id:run.into(),running_revision:record.task.revision,
            project_id:role.project_id.clone(),project_generation:role.project_generation,role:role.role,binding_id:role.binding_id.clone(),
            binding_revision:role.binding_revision,graph:agent.prompt_graph.clone(),agent_receipt_sha256:fingerprint(agent)?,
            owner_review_nonce:new_id(),execution:ExecutionMode::Interactive{limits:InteractiveLimits{max_logical_inputs:2,
                max_provider_rounds:32,max_tool_calls:32,max_bytes:1024*1024,max_lifetime_ms:60_000}},launch_seal:None})
    }
    fn running()->Result<(tempfile::TempDir,StudyStore,String,String,AttemptAgentReceipt)>{
        let dir=tempfile::tempdir()?;let mut store=StudyStore::create(dir.path(),"Fixture","")?;
        let id=store.add_task(spec())?;let a=agent();
        let claim=store.claim_ready(1,&BTreeMap::from([(id.clone(),store.state.task(&id)?.task.revision)]))?.remove(0);
        store.mark_running_with_agent(&id,&claim.run_id,Some(a.clone()))?;
        Ok((dir,store,id,claim.run_id,a))
    }
    #[test]
    fn interactive_receipt_disabled_live_and_bound_to_exact_running_scope()->Result<()>{
        let (_dir,mut store,id,run,_agent)=running()?;let r=receipt(&store,&id,&run)?;
        let before=store.history(0,100)?;
        let action=Action::InteractiveAttempt{receipt:r.clone()};
        assert!(store.append(vec![action.clone()]).is_err(),"live launch cannot publish stage-one mode");
        assert_eq!(store.history(0,100)?,before);
        assert!(!store.state.interactive.contains(&run));
        let text=serde_json::to_string(&action)?;
        assert_eq!(serde_json::to_string(&serde_json::from_str::<Action>(&text)?)?,text);
        let previous=serde_json::to_value(Action::Running{id:id.clone(),run:run.clone(),agent:None,descriptor_reviewed:false})?;
        assert_eq!(previous,serde_json::json!({"kind":"running","id":id,"run":run}));
        // The default mode stays omitted; a marker cannot opt into OneShot.
        assert_eq!(ExecutionMode::default(),ExecutionMode::OneShot);
        let mut bads=vec![];
        let mut bad=r.clone();bad.project_id=new_id();bads.push(bad);
        let mut bad=r.clone();bad.project_generation+=1;bads.push(bad);
        let mut bad=r.clone();bad.task_id=new_id();bads.push(bad);
        let mut bad=r.clone();bad.run_id=new_id();bads.push(bad);
        let mut bad=r.clone();bad.role=StudyAgentRole::Writer;bads.push(bad);
        let mut bad=r.clone();bad.binding_id=new_id();bads.push(bad);
        let mut bad=r.clone();bad.binding_revision+=1;bads.push(bad);
        let mut bad=r.clone();bad.graph=None;bads.push(bad);
        let mut bad=r.clone();bad.agent_receipt_sha256="e".repeat(64);bads.push(bad);
        let mut bad=r.clone();bad.execution=ExecutionMode::OneShot;bads.push(bad);
        let mut bad=r.clone();if let ExecutionMode::Interactive{limits}=&mut bad.execution{limits.max_logical_inputs=1;}bads.push(bad);
        let mut bad=r.clone();bad.running_revision-=1;bads.push(bad);
        for invalid in bads{
            let mut projected=store.state.clone();
            assert!(projected.apply(store.head.seq+1,&Action::InteractiveAttempt{receipt:invalid},false).is_err());
            assert!(!projected.interactive.contains(&run));assert_eq!(projected.revision,store.head.seq);
        }
        let mut resident=store.state.clone();resident.typed_resident_task=Some(id.clone());
        assert!(resident.apply(store.head.seq+1,&action,false).is_err(),"resident cannot be reclassified");
        let mut later=store.state.clone();
        later.apply(store.head.seq+1,&Action::Add{id:new_id(),spec:spec()},false)?;
        assert!(later.apply(store.head.seq+2,&action,false).is_err(),"mode marker must immediately follow Running");
        Ok(())
    }
    #[test]
    fn historical_interactive_receipt_replays_without_authorizing_success_or_retry()->Result<()>{
        let (dir,mut store,id,run,agent)=running()?;let r=receipt(&store,&id,&run)?;
        let before=store.history(0,100)?;
        // Private test writer reproduces a hash-chained historical journal.
        // No production append bypass is introduced.
        super::super::tests::append_legacy_fixture(&mut store,&[Action::InteractiveAttempt{receipt:r.clone()}]);
        assert_eq!(store.state.interactive.receipts.get(&run),Some(&r));
        assert_eq!(store.state.task(&id)?.task.status,TaskStatus::Running);
        assert!(!store.snapshot()?.tasks.iter().find(|t|t.id==id).unwrap().result_usable);
        assert_eq!(&store.history(0,100)?[..before.len()],before.as_slice());
        assert!(store.finish(&id,&run,TaskStatus::Succeeded,"Cannot count unsupported mode as completed").is_err());
        let mut replay=store.state.clone();
        assert!(replay.apply(store.head.seq+1,&Action::Finish{id:id.clone(),run:run.clone(),status:TaskStatus::Succeeded,output:"Unproven result".into()},false).is_err());
        assert!(replay.apply(store.head.seq+1,&Action::InteractiveAttempt{receipt:r.clone()},false).is_err());
        drop(store);
        let mut reopened=StudyStore::open(dir.path())?;
        assert_eq!(reopened.state.interactive.receipts.get(&run),Some(&r));
        assert_eq!(reopened.state.task(&id)?.task.status,TaskStatus::Interrupted);
        assert!(!reopened.snapshot()?.tasks.iter().find(|t|t.id==id).unwrap().result_usable);
        reopened.retry(&id,reopened.state.task(&id)?.task.revision,"Explicit ordinary retry")?;
        let claim=reopened.claim_ready(1,&BTreeMap::from([(id.clone(),reopened.state.task(&id)?.task.revision)]))?.remove(0);
        assert_ne!(claim.run_id,run);
        reopened.mark_running_with_agent(&id,&claim.run_id,Some(agent))?;
        assert!(!reopened.state.interactive.contains(&claim.run_id));
        let mut duplicate=receipt(&reopened,&id,&claim.run_id)?;duplicate.owner_review_nonce=r.owner_review_nonce.clone();
        let mut projection=reopened.state.clone();
        assert!(projection.apply(reopened.head.seq+1,&Action::InteractiveAttempt{receipt:duplicate},false).is_err());
        reopened.finish(&id,&claim.run_id,TaskStatus::Succeeded,"Existing OneShot scheduler semantics")?;
        assert!(reopened.snapshot()?.tasks.iter().find(|t|t.id==id).unwrap().result_usable);
        assert_eq!(reopened.state.interactive.receipts.get(&run),Some(&r));
        Ok(())
    }
    fn checkpoint(store:&StudyStore,mode:&InteractiveAttemptReceipt)->Result<owner_turn::AwaitCheckpoint>{
        let prefix=store.state.interactive.owner_turns.prefix(&mode.run_id).context("Missing lifecycle commitment")?;
        let (checklist_sha256,dependency_fence_sha256)=store.state.interactive_scope_commitments(&mode.task_id,&mode.run_id)?;
        Ok(owner_turn::AwaitCheckpoint{actor:owner_turn::Actor{project_id:mode.project_id.clone(),generation:mode.project_generation,
            task_id:mode.task_id.clone(),run_id:mode.run_id.clone(),task_revision:store.state.task(&mode.task_id)?.task.revision,
            mode_sha256:owner_turn::mode_fingerprint(mode)?,session_epoch:new_id(),remote_sha256:"e".repeat(64),config_revision:1},
            completed_logical_id:new_id(),first_physical_turn:1,final_physical_turn:2,started_count:2,provider_rounds:2,
            tool_calls:1,bounded_bytes:1024,transcript_prefix_sha256:"f".repeat(64),lifecycle_count:prefix.count,lifecycle_prefix_sha256:prefix.sha256.clone(),checklist_sha256,dependency_fence_sha256})
    }
    fn turn(mode:&InteractiveAttemptReceipt,operation:OwnerTurnEvent)->Action{
        Action::InteractiveOwnerTurn{task:mode.task_id.clone(),run:mode.run_id.clone(),operation}
    }
    fn write_history(store:&mut StudyStore,action:Action){
        super::super::tests::append_legacy_fixture(store,&[action]);
    }
    fn reject_replay(store:&StudyStore,action:Action){
        let mut projected=store.state.clone();
        assert!(projected.apply(store.head.seq+1,&action,false).is_err());
        assert_eq!(projected.revision,store.head.seq);
    }
    fn owner_claim()->owner_turn::OwnerClaim{
        owner_turn::OwnerClaim{request_id:new_id(),next_logical_id:new_id(),owner_input_sha256:"a".repeat(64),bound_wire_sha256:"b".repeat(64)}
    }
    #[test]
    fn interactive_owner_checkpoint_requires_exact_lifecycle_prefix_and_no_pending_question()->Result<()>{
        use crate::lifecycle_tools::LifecycleEvent;
        use litshop_plugins::lifecycle_wire::{PhaseReport,QuestionRequest,QuestionOption,OwnerAnswer};
        let (_dir,mut store,id,run,_agent)=running()?;let mode=receipt(&store,&id,&run)?;
        write_history(&mut store,Action::InteractiveAttempt{receipt:mode.clone()});
        let phase=Action::Lifecycle{id:id.clone(),run:run.clone(),index:0,event:LifecycleEvent::Phase{report:PhaseReport{phase:"Preparation".into(),report:"Fixture reviewed evidence".into()}}};
        write_history(&mut store,phase);
        let question=new_id();
        let options=vec![QuestionOption{id:"a".into(),label:"Proceed".into()},QuestionOption{id:"b".into(),label:"Stop".into()}];
        write_history(&mut store,Action::Lifecycle{id:id.clone(),run:run.clone(),index:1,event:LifecycleEvent::Question{
            review_id:question.clone(),request:QuestionRequest{question:"Choose next step".into(),options}}});
        write_history(&mut store,Action::Lifecycle{id:id.clone(),run:run.clone(),index:2,event:LifecycleEvent::QuestionInterrupted{review_id:question.clone()}});
        reject_replay(&store,turn(&mode,OwnerTurnEvent::AwaitingCheckpoint{receipt:checkpoint(&store,&mode)?}));
        write_history(&mut store,Action::Lifecycle{id:id.clone(),run:run.clone(),index:3,event:LifecycleEvent::Answer{
            review_id:question,answer:OwnerAnswer::Option{id:"a".into()}}});
        let correct=checkpoint(&store,&mode)?;
        let before=store.history(0,100)?;
        let action=turn(&mode,OwnerTurnEvent::AwaitingCheckpoint{receipt:correct.clone()});
        assert!(store.append(vec![action.clone()]).is_err(),"stage-three current owner action remains disabled");
        assert_eq!(store.history(0,100)?,before);
        for invalid in {
            let mut bads=vec![];
            let mut b=correct.clone();b.actor.generation+=1;bads.push(b);
            let mut b=correct.clone();b.actor.mode_sha256="0".repeat(64);bads.push(b);
            let mut b=correct.clone();b.actor.task_revision+=1;bads.push(b);
            let mut b=correct.clone();b.started_count+=1;bads.push(b);
            let mut b=correct.clone();b.lifecycle_prefix_sha256="0".repeat(64);bads.push(b);
            let mut b=correct.clone();b.lifecycle_count-=1;bads.push(b);
            let mut b=correct.clone();b.checklist_sha256="0".repeat(64);bads.push(b);
            let mut b=correct.clone();b.dependency_fence_sha256="0".repeat(64);bads.push(b);
            let mut b=correct.clone();b.provider_rounds=32;bads.push(b);
            let mut b=correct.clone();b.tool_calls=32;bads.push(b);
            bads
        }{reject_replay(&store,turn(&mode,OwnerTurnEvent::AwaitingCheckpoint{receipt:invalid}));}
        let wire=serde_json::to_string(&action)?;
        assert_eq!(serde_json::to_string(&serde_json::from_str::<Action>(&wire)?)?,wire);
        write_history(&mut store,action.clone());
        let row=store.state.interactive.owner_turns.rows.get(&run).context("Missing owner turn history")?;
        assert_eq!(row.checkpoint,correct);
        assert_eq!(row.state,owner_turn::OwnerTurnState::AwaitingCheckpoint);
        assert!(row.retired.is_none());
        let checkpoint_seq=row.sequence;
        reject_replay(&store,action);
        let mut changed=store.state.clone();
        changed.apply(store.head.seq+1,&Action::TodoAdd{id:new_id(),task:id.clone(),expected_task:correct.actor.task_revision,
            run:Some(run.clone()),title:"Later owner checklist".into()},false)?;
        assert!(changed.apply(store.head.seq+2,&turn(&mode,OwnerTurnEvent::Claim{expected:checkpoint_seq,claim:owner_claim()}),false).is_err());
        // Same recorded checkpoint cannot ignore a later lifecycle change,
        // even when the task revision itself did not move.
        write_history(&mut store,Action::Lifecycle{id:id.clone(),run:run.clone(),index:4,
            event:LifecycleEvent::Phase{report:PhaseReport{phase:"Changed".into(),report:"Another effect".into()}}});
        reject_replay(&store,turn(&mode,OwnerTurnEvent::Claim{expected:checkpoint_seq,claim:owner_claim()}));
        Ok(())
    }

    #[test]
    fn interactive_ready_identity_distinguishes_launch_and_running_revisions()->Result<()>{
        use litshop_plugins::agent_loop::{LoopBinding,LoopKey,LoopProtocol,LoopTerminal,TaskAttemptBinding,TerminalReason};
        let (_dir,mut store,id,run,agent)=running()?;let mode=receipt(&store,&id,&run)?;
        write_history(&mut store,Action::InteractiveAttempt{receipt:mode.clone()});
        let first=checkpoint(&store,&mode)?;
        let record=store.state.task(&id)?;
        let pending=record.claim_from_revision.context("Missing original Claim source revision")?;
        assert!(pending<mode.running_revision);
        let mut launch=LoopBinding{local_id:run.clone(),session_epoch:first.actor.session_epoch.clone(),
            profile_id:agent.profile_id,profile_revision:agent.profile_revision,config_revision:first.actor.config_revision,
            authority_fingerprint:"a".repeat(64),protocol:LoopProtocol::Xml,
            task_attempt:Some(TaskAttemptBinding{project_id:mode.project_id.clone(),project_revision:mode.project_generation,
                task_id:id.clone(),task_revision:pending,run_id:run.clone()}),allowed_tools:BTreeSet::from(["complete".into()]),requires_completion_report:true};
        let terminal=LoopTerminal{key:LoopKey{session_epoch:first.actor.session_epoch.clone(),logical_id:first.completed_logical_id.clone()},
            reason:TerminalReason::AwaitingOwnerInput,initial_turn:Some(first.first_physical_turn),final_turn:Some(first.final_physical_turn),
            provider_rounds:first.provider_rounds,admitted_tool_calls:first.tool_calls,bounded_bytes:first.bounded_bytes,
            provider_end_turn_verified:true,lifecycle_report:None,queue_may_advance:false};
        let prefix=store.state.interactive.owner_turns.prefix(&run).context("Missing exact lifecycle prefix")?;
        let (checklist,deps)=store.state.interactive_scope_commitments(&id,&run)?;
        let check=|f:&owner_turn::AwaitCheckpoint,l:&LoopBinding,t:&LoopTerminal|
            f.validate_ready_identity(&mode,record,l,t,prefix,&checklist,&deps);
        check(&first,&launch,&terminal)?;
        launch.protocol=LoopProtocol::Native;
        assert!(check(&first,&launch,&terminal).is_err(),"Native first logical input has one physical provider round");
        let mut native=first.clone();native.final_physical_turn=1;native.started_count=1;native.provider_rounds=1;
        let mut native_terminal=terminal.clone();native_terminal.final_turn=Some(1);native_terminal.provider_rounds=1;
        check(&native,&launch,&native_terminal)?;
        launch.protocol=LoopProtocol::Xml;
        for bad in {
            let mut v=vec![];
            let mut b=launch.clone();b.task_attempt.as_mut().unwrap().task_revision=mode.running_revision;v.push(b);
            let mut b=launch.clone();b.task_attempt.as_mut().unwrap().project_id=new_id();v.push(b);
            let mut b=launch.clone();b.task_attempt.as_mut().unwrap().project_revision+=1;v.push(b);
            let mut b=launch.clone();b.task_attempt.as_mut().unwrap().task_id=new_id();v.push(b);
            let mut b=launch.clone();b.task_attempt.as_mut().unwrap().run_id=new_id();v.push(b);
            let mut b=launch.clone();b.task_attempt=None;v.push(b);
            let mut b=launch.clone();b.local_id=new_id();v.push(b);
            let mut b=launch.clone();b.session_epoch=new_id();v.push(b);
            let mut b=launch.clone();b.config_revision+=1;v.push(b);
            let mut b=launch.clone();b.profile_revision+=1;v.push(b);
            let mut b=launch.clone();b.allowed_tools.clear();v.push(b);
            let mut b=launch.clone();b.requires_completion_report=false;v.push(b);
            let mut b=launch.clone();b.protocol=LoopProtocol::Plain;v.push(b);
            v
        }{assert!(check(&first,&bad,&terminal).is_err());}
        for bad in {
            let mut v=vec![];
            let mut b=terminal.clone();b.key.session_epoch=new_id();v.push(b);
            let mut b=terminal.clone();b.key.logical_id=new_id();v.push(b);
            let mut b=terminal.clone();b.reason=TerminalReason::Completed;v.push(b);
            let mut b=terminal.clone();b.final_turn=None;v.push(b);
            let mut b=terminal.clone();b.provider_rounds-=1;v.push(b);
            let mut b=terminal.clone();b.admitted_tool_calls+=1;v.push(b);
            let mut b=terminal.clone();b.bounded_bytes+=1;v.push(b);
            let mut b=terminal.clone();b.provider_end_turn_verified=false;v.push(b);
            let mut b=terminal.clone();b.queue_may_advance=true;v.push(b);
            v
        }{assert!(check(&first,&launch,&bad).is_err());}
        let mut bad=first.clone();bad.actor.task_revision=pending;
        assert!(check(&bad,&launch,&terminal).is_err(),"Pending revision cannot masquerade as live Running checkpoint");
        // Successful identity comparison still does not admit an event,
        // let alone authorize ACP dispatch.
        assert!(store.append(vec![turn(&mode,OwnerTurnEvent::AwaitingCheckpoint{receipt:first})]).is_err());
        Ok(())
    }

    #[test]
    fn interactive_owner_stale_source_settles_exact_claim_without_admission()->Result<()>{
        use crate::lifecycle_tools::LifecycleEvent;
        use litshop_plugins::lifecycle_wire::PhaseReport;
        use owner_turn::{OwnerTurnState,HostAdmitted,Retired};
        for drift in ["checklist","lifecycle","dependency"]{
            for after_intent in [false,true]{
                let dir=tempfile::tempdir()?;let mut store=StudyStore::create(dir.path(),"Fixture","")?;
                let dep=store.add_task(TaskSpec{title:"Dependency".into(),..spec()})?;
                let dep_run=store.claim_ready(1,&BTreeMap::from([(dep.clone(),store.state.task(&dep)?.task.revision)]))?.remove(0);
                store.mark_running(&dep,&dep_run.run_id)?;
                store.finish(&dep,&dep_run.run_id,TaskStatus::Succeeded,"Reviewed dependency")?;
                let id=store.add_task(TaskSpec{dependencies:vec![dep.clone()],..spec()})?;
                let run=store.claim_ready(1,&BTreeMap::from([(id.clone(),store.state.task(&id)?.task.revision)]))?.remove(0).run_id;
                store.mark_running_with_agent(&id,&run,Some(agent()))?;
                let mode=receipt(&store,&id,&run)?;
                write_history(&mut store,Action::InteractiveAttempt{receipt:mode.clone()});
                let first=checkpoint(&store,&mode)?;
                write_history(&mut store,turn(&mode,OwnerTurnEvent::AwaitingCheckpoint{receipt:first.clone()}));
                let claim=owner_claim();let checkpoint_seq=store.head.seq;
                write_history(&mut store,turn(&mode,OwnerTurnEvent::Claim{expected:checkpoint_seq,claim:claim.clone()}));
                if after_intent{
                    let expected=store.head.seq;
                    write_history(&mut store,turn(&mode,OwnerTurnEvent::Intent{expected,request_id:claim.request_id.clone(),bound_wire_sha256:claim.bound_wire_sha256.clone()}));
                }
                let pending=store.state.interactive.owner_turns.rows[&run].clone();
                let expected=pending.sequence;
                match drift{
                    "checklist"=>write_history(&mut store,Action::TodoAdd{id:new_id(),task:id.clone(),expected_task:first.actor.task_revision,
                        run:Some(run.clone()),title:"Changed checklist".into()}),
                    "lifecycle"=>write_history(&mut store,Action::Lifecycle{id:id.clone(),run:run.clone(),index:0,
                        event:LifecycleEvent::Phase{report:PhaseReport{phase:"Changed".into(),report:"New observation".into()}}}),
                    _=>{
                        // Historical completed checklist edits still replay,
                        // but strict current dependency evaluation rejects
                        // consumption of that now-unusable result.
                        let dep_revision=store.state.task(&dep)?.task.revision;
                        write_history(&mut store,Action::TodoAdd{id:new_id(),task:dep.clone(),expected_task:dep_revision,
                            run:None,title:"Withdraw dependency review".into()});
                        assert!(store.state.interactive_scope_commitments(&id,&run).is_err());
                    }
                }
                // Exact pending request and sequence alone may never grant
                // admission once the source has changed.
                let intent=turn(&mode,OwnerTurnEvent::Intent{expected,request_id:claim.request_id.clone(),bound_wire_sha256:claim.bound_wire_sha256.clone()});
                let admitted=HostAdmitted{actor:first.actor.clone(),request_id:claim.request_id.clone(),
                    logical_id:claim.next_logical_id.clone(),physical_turn:3,started_count:3,bound_wire_sha256:claim.bound_wire_sha256.clone()};
                reject_replay(&store,intent.clone());
                reject_replay(&store,turn(&mode,OwnerTurnEvent::HostAdmitted{expected,receipt:admitted.clone()}));
                let settle=|seq,request_id:String|if after_intent{
                    OwnerTurnEvent::Uncertain{expected:seq,request_id}
                }else{
                    OwnerTurnEvent::RejectedBeforeIntent{expected:seq,request_id}
                };
                reject_replay(&store,turn(&mode,settle(expected-1,claim.request_id.clone())));
                reject_replay(&store,turn(&mode,settle(expected,new_id())));
                reject_replay(&store,Action::InteractiveOwnerTurn{task:dep.clone(),run:run.clone(),operation:settle(expected,claim.request_id.clone())});
                let wrong_stage=if after_intent{OwnerTurnEvent::RejectedBeforeIntent{expected,request_id:claim.request_id.clone()}}
                    else{OwnerTurnEvent::Uncertain{expected,request_id:claim.request_id.clone()}};
                reject_replay(&store,turn(&mode,wrong_stage));
                let action=turn(&mode,settle(expected,claim.request_id.clone()));
                let before=store.history(0,100)?;
                assert!(store.append(vec![action.clone()]).is_err(),"current settlement append stays disabled");
                assert_eq!(store.history(0,100)?,before);
                assert_eq!(store.state.interactive.owner_turns.rows[&run],pending);
                write_history(&mut store,action.clone());
                let settled=store.state.interactive.owner_turns.rows[&run].clone();
                assert_eq!(settled.checkpoint,first);
                assert_eq!(settled.state,if after_intent{OwnerTurnState::Uncertain{claim:claim.clone()}}
                    else{OwnerTurnState::RejectedBeforeIntent{claim:claim.clone()}});
                assert!(settled.retired.is_none());
                reject_replay(&store,action);
                reject_replay(&store,turn(&mode,settle(settled.sequence,claim.request_id.clone())));
                reject_replay(&store,turn(&mode,OwnerTurnEvent::Intent{expected:settled.sequence,request_id:claim.request_id.clone(),bound_wire_sha256:claim.bound_wire_sha256.clone()}));
                reject_replay(&store,turn(&mode,OwnerTurnEvent::HostAdmitted{expected:settled.sequence,receipt:admitted}));
                assert!(store.finish(&id,&run,TaskStatus::Succeeded,"No demonstrated completion").is_err());
                let saved=store.history(0,100)?;
                drop(store);
                let reopened=StudyStore::open(dir.path())?;
                assert_eq!(&reopened.history(0,100)?[..saved.len()],saved.as_slice());
                let row=&reopened.state.interactive.owner_turns.rows[&run];
                assert_eq!(row.sequence,settled.sequence);assert_eq!(row.state,settled.state);
                assert_eq!(row.retired,Some((reopened.head.seq,if after_intent{Retired::RecordedUncertainty}else{Retired::RejectedBeforeIntent})));
                reject_replay(&reopened,turn(&mode,settle(row.sequence,claim.request_id.clone())));
            }
        }
        Ok(())
    }

    #[test]
    fn interactive_owner_intent_recovery_preserves_exact_receipt_without_replay()->Result<()>{
        use owner_turn::{OwnerTurnState,HostAdmitted,Retired};
        for outcome in ["claimed","intent","rejected","admitted","uncertain"]{
            let (dir,mut store,id,run,_agent)=running()?;let mode=receipt(&store,&id,&run)?;
            write_history(&mut store,Action::InteractiveAttempt{receipt:mode.clone()});
            let first=checkpoint(&store,&mode)?;
            write_history(&mut store,turn(&mode,OwnerTurnEvent::AwaitingCheckpoint{receipt:first.clone()}));
            let checkpoint_seq=store.head.seq;let claim=owner_claim();
            reject_replay(&store,turn(&mode,OwnerTurnEvent::Claim{expected:checkpoint_seq-1,claim:claim.clone()}));
            write_history(&mut store,turn(&mode,OwnerTurnEvent::Claim{expected:checkpoint_seq,claim:claim.clone()}));
            let claimed_seq=store.head.seq;
            reject_replay(&store,turn(&mode,OwnerTurnEvent::Claim{expected:claimed_seq,claim:claim.clone()}));
            let intent=turn(&mode,OwnerTurnEvent::Intent{expected:claimed_seq,request_id:claim.request_id.clone(),bound_wire_sha256:claim.bound_wire_sha256.clone()});
            reject_replay(&store,turn(&mode,OwnerTurnEvent::Intent{expected:claimed_seq,request_id:claim.request_id.clone(),bound_wire_sha256:"0".repeat(64)}));
            let retired=match outcome{
                "claimed"=>Retired::NoIntentionRecorded,
                "rejected"=>{
                    write_history(&mut store,turn(&mode,OwnerTurnEvent::RejectedBeforeIntent{expected:claimed_seq,request_id:claim.request_id.clone()}));
                    reject_replay(&store,intent);Retired::RejectedBeforeIntent
                }
                _=>{
                    assert!(store.append(vec![intent.clone()]).is_err());write_history(&mut store,intent);
                    let intent_seq=store.head.seq;
                    reject_replay(&store,turn(&mode,OwnerTurnEvent::RejectedBeforeIntent{expected:intent_seq,request_id:claim.request_id.clone()}));
                    let accepted=HostAdmitted{actor:first.actor.clone(),request_id:claim.request_id.clone(),
                        logical_id:claim.next_logical_id.clone(),physical_turn:3,started_count:3,bound_wire_sha256:claim.bound_wire_sha256.clone()};
                    for invalid in {
                        let mut bads=vec![];
                        let mut b=accepted.clone();b.actor.session_epoch=new_id();bads.push(b);
                        let mut b=accepted.clone();b.actor.config_revision+=1;bads.push(b);
                        let mut b=accepted.clone();b.logical_id=new_id();bads.push(b);
                        let mut b=accepted.clone();b.physical_turn+=1;bads.push(b);
                        let mut b=accepted.clone();b.started_count+=1;bads.push(b);
                        let mut b=accepted.clone();b.bound_wire_sha256="0".repeat(64);bads.push(b);
                        bads
                    }{reject_replay(&store,turn(&mode,OwnerTurnEvent::HostAdmitted{expected:intent_seq,receipt:invalid}));}
                    match outcome{
                        "admitted"=>{
                            write_history(&mut store,turn(&mode,OwnerTurnEvent::HostAdmitted{expected:intent_seq,receipt:accepted.clone()}));
                            assert_eq!(store.state.interactive.owner_turns.rows[&run].state,OwnerTurnState::HostAdmitted{claim:claim.clone(),receipt:accepted.clone()});
                            reject_replay(&store,turn(&mode,OwnerTurnEvent::HostAdmitted{expected:intent_seq,receipt:accepted}));
                            Retired::RecordedHostAdmission
                        }
                        "uncertain"=>{
                            write_history(&mut store,turn(&mode,OwnerTurnEvent::Uncertain{expected:intent_seq,request_id:claim.request_id.clone()}));
                            reject_replay(&store,turn(&mode,OwnerTurnEvent::HostAdmitted{expected:store.head.seq,receipt:accepted}));
                            Retired::RecordedUncertainty
                        }
                        _=>Retired::UncertainAdmission,
                    }
                }
            };
            let saved=store.state.interactive.owner_turns.rows[&run].clone();
            let before=store.history(0,100)?;
            assert!(saved.retired.is_none());
            assert!(store.finish(&id,&run,TaskStatus::Succeeded,"Not a verified task completion").is_err());
            drop(store);
            let mut reopened=StudyStore::open(dir.path())?;
            assert_eq!(reopened.state.task(&id)?.task.status,TaskStatus::Interrupted);
            assert_eq!(&reopened.history(0,100)?[..before.len()],before.as_slice());
            let row=&reopened.state.interactive.owner_turns.rows[&run];
            assert_eq!(row.sequence,saved.sequence);assert_eq!(row.state,saved.state);
            assert_eq!(row.retired,Some((reopened.head.seq,retired)));
            reject_replay(&reopened,turn(&mode,OwnerTurnEvent::Claim{expected:saved.sequence,claim:claim.clone()}));
            reopened.retry(&id,reopened.state.task(&id)?.task.revision,"Ordinary retry")?;
            let next=reopened.claim_ready(1,&BTreeMap::from([(id.clone(),reopened.state.task(&id)?.task.revision)]))?.remove(0);
            assert_ne!(next.run_id,run);assert!(!reopened.state.interactive.owner_turns.rows.contains_key(&next.run_id));
        }
        Ok(())
    }

}
