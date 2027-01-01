//! Replay contract for the first explicit owner continuation of an
//! interactive task. No production writer or transport can admit this action.
//! The same scheduler journal is the sole authority; derived maps are only
//! indexes for exact historical validation. No duplicated transcript text.
use super::*;
use crate::lifecycle_tools::LifecycleEvent;

fn digest<T:Serialize>(value:&T)->Result<String>{
    Ok(format!("{:x}",Sha256::digest(serde_json::to_vec(value)?)))
}
fn valid_digest(value:&str)->bool{
    value.len()==64&&value.bytes().all(|b|b.is_ascii_digit()||matches!(b,b'a'..=b'f'))
}
fn host_uuid(value:&str)->bool{
    Uuid::parse_str(value).is_ok_and(|u|u.to_string()==value&&u.get_version_num()==4)
}
#[derive(Clone,Debug,Eq,PartialEq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::study_scheduler) struct Actor{
    pub(in crate::study_scheduler) project_id:String,pub(in crate::study_scheduler) generation:u64,pub(in crate::study_scheduler) task_id:String,pub(in crate::study_scheduler) run_id:String,
    pub(in crate::study_scheduler) task_revision:u64,pub(in crate::study_scheduler) mode_sha256:String,
    pub(in crate::study_scheduler) session_epoch:String,pub(in crate::study_scheduler) remote_sha256:String,pub(in crate::study_scheduler) config_revision:u64,
}
impl Actor{
    fn validate(&self,mode:&InteractiveAttemptReceipt,record:&TaskRecord)->Result<()>{
        ensure!(self.project_id==mode.project_id&&self.generation==mode.project_generation&&self.task_id==mode.task_id
            &&self.run_id==mode.run_id&&self.mode_sha256==digest(mode)?&&self.task_revision==record.task.revision
            &&record.task.status==TaskStatus::Running&&record.task.active_run.as_deref()==Some(self.run_id.as_str())
            &&record.timeline.last_run.as_deref()==Some(self.run_id.as_str())
            &&host_uuid(&self.session_epoch)&&valid_digest(&self.remote_sha256)&&self.config_revision>0,
            "Interactive owner turn actor differs from exact recorded task/mode");
        let agent=record.timeline.last_agent.as_ref().context("Recorded interactive agent unavailable")?;
        ensure!(fingerprint(agent)?==mode.agent_receipt_sha256&&agent.prompt_graph==mode.graph,
            "Interactive owner turn agent or graph changed");
        if let Some(pin)=&record.graph_pin{
            ensure!(pin.project_id==mode.project_id&&pin.project_generation==mode.project_generation
                &&Some(&pin.graph)==mode.graph.as_ref(),"Interactive owner turn graph pin changed");
        }
        Ok(())
    }
}

/// Derived commitment to actual ordered Lifecycle actions for this run.
/// Legacy attempts do not allocate or alter any such commitment.
#[derive(Clone,Debug,Eq,PartialEq)]
pub(in crate::study_scheduler) struct LifecyclePrefix{
    pub(in crate::study_scheduler) count:u32,pub(in crate::study_scheduler) sha256:String,pending_question:Option<String>,question_interrupted:bool,completed:bool,
    completion_sha256:Option<String>,completion_output_sha256:Option<String>,
}
impl LifecyclePrefix{
    fn empty()->Self{
        Self{count:0,sha256:format!("{:x}",Sha256::digest(b"litshop.interactive.lifecycle.v1")),
            pending_question:None,question_interrupted:false,completed:false,completion_sha256:None,completion_output_sha256:None}
    }
    fn append(&mut self,index:u32,event:&LifecycleEvent)->Result<()>{
        ensure!(index==self.count&&index<128&&!self.completed,"Interactive lifecycle prefix changed");
        let mut next=self.clone();
        match event{
            LifecycleEvent::Question{review_id,..}=>{
                ensure!(next.pending_question.is_none()&&host_uuid(review_id),"Interactive lifecycle question order changed");
                next.pending_question=Some(review_id.clone());next.question_interrupted=false;
            }
            LifecycleEvent::Answer{review_id,..}|LifecycleEvent::QuestionDenied{review_id}=>{
                ensure!(next.pending_question.as_deref()==Some(review_id.as_str()),"Interactive lifecycle answer differs from pending question");
                next.pending_question=None;next.question_interrupted=false;
            }
            LifecycleEvent::QuestionInterrupted{review_id}=>{
                // The actual LifecycleLease retains an interrupted question
                // pending explicit owner settlement. It is not a Ready state.
                ensure!(next.pending_question.as_deref()==Some(review_id.as_str())&&!next.question_interrupted,
                    "Interactive lifecycle interrupted question differs");
                next.question_interrupted=true;
            }
            LifecycleEvent::Completion{report}=>{
                ensure!(next.pending_question.is_none(),"Interactive lifecycle completion with pending question");
                next.completed=true;
                if report.claimed_ready(){
                    next.completion_sha256=Some(digest(report)?);
                    next.completion_output_sha256=Some(format!("{:x}",Sha256::digest(report.report.as_bytes())));
                }
            }
            _=>ensure!(next.pending_question.is_none(),"Interactive lifecycle event while owner review pending"),
        }
        next.sha256=digest(&(self.sha256.as_str(),index,event))?;next.count+=1;
        *self=next;Ok(())
    }
}
/// Metadata of a verified first logical terminal AwaitingOwnerInput.
/// Live proof and the exact actual transcript prefix must be supplied by
/// a future move-only host checkpoint, not inferred from this data.
#[derive(Clone,Debug,Eq,PartialEq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::study_scheduler) struct AwaitCheckpoint{
    pub(in crate::study_scheduler) actor:Actor,pub(in crate::study_scheduler) completed_logical_id:String,pub(in crate::study_scheduler) first_physical_turn:u64,
    pub(in crate::study_scheduler) final_physical_turn:u64,pub(in crate::study_scheduler) started_count:u64,pub(in crate::study_scheduler) provider_rounds:u32,
    pub(in crate::study_scheduler) tool_calls:u32,pub(in crate::study_scheduler) bounded_bytes:u64,pub(in crate::study_scheduler) transcript_prefix_sha256:String,
    pub(in crate::study_scheduler) lifecycle_count:u32,pub(in crate::study_scheduler) lifecycle_prefix_sha256:String,
    pub(in crate::study_scheduler) checklist_sha256:String,pub(in crate::study_scheduler) dependency_fence_sha256:String,
}
impl AwaitCheckpoint{
    fn validate(&self,mode:&InteractiveAttemptReceipt,record:&TaskRecord,prefix:&LifecyclePrefix,checklist_sha:&str,dependency_sha:&str)->Result<()>{
        self.actor.validate(mode,record)?;
        let ExecutionMode::Interactive{limits}=&mode.execution else{anyhow::bail!("Interactive receipt missing")};
        // First fresh scheduled logical input begins at physical turn one;
        // its XML continuations contribute actual physical rounds, not new
        // logical inputs. No arbitrary historical/resumed counter guesses.
        ensure!(host_uuid(&self.completed_logical_id)&&self.first_physical_turn==1
            &&self.final_physical_turn>0&&self.started_count==self.final_physical_turn
            &&u64::from(self.provider_rounds)==self.final_physical_turn
            &&self.provider_rounds<limits.max_provider_rounds&&self.tool_calls<limits.max_tool_calls
            &&self.bounded_bytes>0&&self.bounded_bytes<limits.max_bytes
            &&valid_digest(&self.transcript_prefix_sha256)&&self.lifecycle_count==record.lifecycle_next
            &&self.lifecycle_count==prefix.count&&self.lifecycle_prefix_sha256==prefix.sha256
            &&self.checklist_sha256==checklist_sha&&self.dependency_fence_sha256==dependency_sha
            &&prefix.pending_question.is_none()&&!prefix.completed,
            "Invalid first interactive AwaitingOwnerInput checkpoint");
        Ok(())
    }

    #[cfg(test)]
    pub(in crate::study_scheduler) fn validate_reserved_scope(&self,mode:&InteractiveAttemptReceipt,record:&TaskRecord,
        prefix:&LifecyclePrefix,checklist_sha:&str,dependency_sha:&str)->Result<()>{
        self.validate(mode,record,prefix,checklist_sha,dependency_sha)
    }

    /// Reconstruct the *actual* frozen lifecycle prefix from its existing
    /// lease snapshot, not a new scheduler state synthesized after review.
    /// This snapshot/check runs outside the SessionManager State mutex.
    #[cfg(test)]
    pub(in crate::study_scheduler) fn matches_live_lifecycle(&self,snapshot:&crate::lifecycle_tools::LifecycleSnapshot)->bool{
        if snapshot.revoked||snapshot.completion.is_some()||snapshot.pending_question.is_some()
            ||snapshot.binding.project.as_deref()!=Some(self.actor.project_id.as_str())
            ||snapshot.binding.task.as_deref()!=Some(self.actor.task_id.as_str())
            ||snapshot.binding.attempt!=self.actor.run_id||snapshot.binding.conversation!=self.actor.run_id{return false}
        let mut prefix=LifecyclePrefix::empty();
        for (index,event) in snapshot.events.iter().enumerate(){
            if prefix.append(index as u32,event).is_err(){return false}
        }
        prefix.count==self.lifecycle_count&&prefix.sha256==self.lifecycle_prefix_sha256&&prefix.pending_question.is_none()&&!prefix.completed
    }

    /// Pure cross-layer identity check for future live Ready reservation.
    /// A launch binding is frozen at Claim's *pending* source revision,
    /// whereas the checkpoint binds the resulting *Running* revision.
    /// This compares both to existing authoritative journal evidence;
    /// a constructed LoopBinding/LoopTerminal is NOT an admission proof.
    /// No live caller or production action may use this fixture gate.
    #[cfg(test)]
    pub(in crate::study_scheduler) fn validate_ready_identity(&self,mode:&InteractiveAttemptReceipt,record:&TaskRecord,
        launch:&litshop_plugins::agent_loop::LoopBinding,terminal:&litshop_plugins::agent_loop::LoopTerminal,
        prefix:&LifecyclePrefix,checklist_sha:&str,dependency_sha:&str)->Result<()>{
        use litshop_plugins::agent_loop::{LoopProtocol,TerminalReason};
        self.validate(mode,record,prefix,checklist_sha,dependency_sha)?;
        let task=launch.task_attempt.as_ref().context("Interactive Ready requires exact launch task binding")?;
        let agent=record.timeline.last_agent.as_ref().context("Recorded interactive agent unavailable")?;
        ensure!(record.claim_from_revision==Some(task.task_revision)&&task.task_revision<mode.running_revision
            &&self.actor.task_revision==mode.running_revision
            &&task.project_id==mode.project_id&&task.project_revision==mode.project_generation
            &&task.task_id==mode.task_id&&task.run_id==mode.run_id&&launch.local_id==mode.run_id
            &&launch.session_epoch==self.actor.session_epoch&&launch.config_revision==self.actor.config_revision
            &&launch.profile_id==agent.profile_id&&launch.profile_revision==agent.profile_revision
            &&valid_digest(&launch.authority_fingerprint)&&launch.requires_completion_report&&launch.allowed_tools.contains("complete")
            &&matches!(launch.protocol,LoopProtocol::Native|LoopProtocol::Xml)
            &&(launch.protocol!=LoopProtocol::Native||self.provider_rounds==1),
            "Interactive Ready launch or Running revision differs from journal");
        ensure!(terminal.reason==TerminalReason::AwaitingOwnerInput&&terminal.key.session_epoch==self.actor.session_epoch
            &&terminal.key.logical_id==self.completed_logical_id
            &&terminal.initial_turn==Some(self.first_physical_turn)&&terminal.final_turn==Some(self.final_physical_turn)
            &&terminal.provider_rounds==self.provider_rounds&&terminal.admitted_tool_calls==self.tool_calls
            &&terminal.bounded_bytes==self.bounded_bytes&&terminal.provider_end_turn_verified
            &&terminal.lifecycle_report.is_none()&&!terminal.queue_may_advance,
            "Interactive Ready logical terminal differs from checkpoint");
        Ok(())
    }
}

/// No text or model profile is copied to the scheduler. The first digest is
/// exactly the reviewed safe owner-input copy; the second is the actual
/// frozen provider payload (including then-current environment blocks).
#[derive(Clone,Debug,Eq,PartialEq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::study_scheduler) struct OwnerClaim{
    pub(in crate::study_scheduler) request_id:String,pub(in crate::study_scheduler) next_logical_id:String,
    pub(in crate::study_scheduler) owner_input_sha256:String,pub(in crate::study_scheduler) bound_wire_sha256:String,
}
impl OwnerClaim{
    fn validate(&self,checkpoint:&AwaitCheckpoint)->Result<()>{
        ensure!(host_uuid(&self.request_id)&&host_uuid(&self.next_logical_id)
            &&self.request_id!=self.next_logical_id&&self.next_logical_id!=checkpoint.completed_logical_id
            &&valid_digest(&self.owner_input_sha256)&&valid_digest(&self.bound_wire_sha256),
            "Invalid owner continuation claim");
        Ok(())
    }
}
#[derive(Clone,Debug,Eq,PartialEq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::study_scheduler) struct HostAdmitted{
    pub(in crate::study_scheduler) actor:Actor,pub(in crate::study_scheduler) request_id:String,pub(in crate::study_scheduler) logical_id:String,
    pub(in crate::study_scheduler) physical_turn:u64,pub(in crate::study_scheduler) started_count:u64,pub(in crate::study_scheduler) bound_wire_sha256:String,
}
impl HostAdmitted{
    fn validate(&self,checkpoint:&AwaitCheckpoint,claim:&OwnerClaim)->Result<()>{
        ensure!(self.actor==checkpoint.actor&&self.request_id==claim.request_id&&self.logical_id==claim.next_logical_id
            &&checkpoint.final_physical_turn.checked_add(1)==Some(self.physical_turn)
            &&checkpoint.started_count.checked_add(1)==Some(self.started_count)&&self.bound_wire_sha256==claim.bound_wire_sha256,
            "Host admission receipt differs from exact owner intention");
        Ok(())
    }
}

#[derive(Clone,Debug,Eq,PartialEq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::study_scheduler) struct FinalCompletion{
    pub(in crate::study_scheduler) actor:Actor,pub(in crate::study_scheduler) logical_id:String,
    pub(in crate::study_scheduler) initial_turn:u64,pub(in crate::study_scheduler) final_turn:u64,
    pub(in crate::study_scheduler) provider_rounds:u32,pub(in crate::study_scheduler) tool_calls:u32,pub(in crate::study_scheduler) bounded_bytes:u64,
    pub(in crate::study_scheduler) transcript_sha256:String,pub(in crate::study_scheduler) report_sha256:String,
    pub(in crate::study_scheduler) output_sha256:String,
}

#[derive(Clone,Debug,Eq,PartialEq,Serialize,Deserialize)]
#[serde(tag="step",rename_all="snake_case",deny_unknown_fields)]
pub(in crate::study_scheduler) enum OwnerTurnEvent{
    AwaitingCheckpoint{receipt:AwaitCheckpoint},
    Claim{expected:u64,claim:OwnerClaim},
    Intent{expected:u64,request_id:String,bound_wire_sha256:String},
    RejectedBeforeIntent{expected:u64,request_id:String},
    HostAdmitted{expected:u64,receipt:HostAdmitted},
    Uncertain{expected:u64,request_id:String},
    FinalCompleted{expected:u64,receipt:FinalCompletion},
}
#[derive(Clone,Debug,Eq,PartialEq)]
pub(in crate::study_scheduler) enum OwnerTurnState{
    AwaitingCheckpoint,
    Claimed{claim:OwnerClaim},
    Intent{claim:OwnerClaim},
    RejectedBeforeIntent{claim:OwnerClaim},
    HostAdmitted{claim:OwnerClaim,receipt:HostAdmitted},
    Uncertain{claim:OwnerClaim},
}
#[derive(Clone,Debug,Eq,PartialEq)]
pub(in crate::study_scheduler) enum Retired{
    NoIntentionRecorded,UncertainAdmission,RecordedHostAdmission,RecordedUncertainty,RejectedBeforeIntent,
}
#[derive(Clone,Debug,Eq,PartialEq)]
pub(in crate::study_scheduler) struct OwnerTurnRecord{
    pub(in crate::study_scheduler) sequence:u64,pub(in crate::study_scheduler) checkpoint:AwaitCheckpoint,pub(in crate::study_scheduler) state:OwnerTurnState,
    pub(in crate::study_scheduler) retired:Option<(u64,Retired)>,
    pub(in crate::study_scheduler) final_completion:Option<(u64,FinalCompletion)>,
}
#[derive(Clone,Default)]
pub(in crate::study_scheduler) struct OwnerTurnProjection{
    prefixes:BTreeMap<String,LifecyclePrefix>,
    pub(in crate::study_scheduler) rows:BTreeMap<String,OwnerTurnRecord>,
    requests:BTreeSet<String>,
    logical_ids:BTreeSet<String>,
}
impl OwnerTurnProjection{
    pub(in crate::study_scheduler) fn begin(&mut self,run:&str)->Result<()>{
        ensure!(!self.prefixes.contains_key(run),"Interactive lifecycle tracking already exists");
        self.prefixes.insert(run.into(),LifecyclePrefix::empty());Ok(())
    }
    pub(in crate::study_scheduler) fn observe_lifecycle(&mut self,run:&str,index:u32,event:&LifecycleEvent)->Result<()>{
        if let Some(prefix)=self.prefixes.get_mut(run){prefix.append(index,event)?;}
        Ok(())
    }
    pub(in crate::study_scheduler) fn retire(&mut self,run:&str,seq:u64){
        if let Some(row)=self.rows.get_mut(run){
            if row.retired.is_none(){
                // Derived exclusively from the existing actual terminal or
                // Recover action; preserve the source receipt and its original
                // state. No implicit resend or admission proof.
                let reason=match &row.state{
                    OwnerTurnState::AwaitingCheckpoint|OwnerTurnState::Claimed{..}=>Retired::NoIntentionRecorded,
                    OwnerTurnState::Intent{..}=>Retired::UncertainAdmission,
                    OwnerTurnState::HostAdmitted{..}=>Retired::RecordedHostAdmission,
                    OwnerTurnState::Uncertain{..}=>Retired::RecordedUncertainty,
                    OwnerTurnState::RejectedBeforeIntent{..}=>Retired::RejectedBeforeIntent,
                };
                row.retired=Some((seq,reason));
            }
        }
    }
    pub(in crate::study_scheduler) fn pending_settlements(&self)->u64{
        self.rows.values().filter(|row|row.retired.is_none()&&matches!(&row.state,OwnerTurnState::Claimed{..}|OwnerTurnState::Intent{..})).count() as u64
    }
    #[cfg(test)]
    pub(in crate::study_scheduler) fn prefix(&self,run:&str)->Option<&LifecyclePrefix>{self.prefixes.get(run)}
    /// Settlement records an already-consumed Ready window's refusal or
    /// possible-send uncertainty. It conveys no admission authority. Its
    /// identity is the original immutable mode/actor plus exact journal
    /// sequence and request; do not demand that the now-stale source can
    /// still authorize an input. Existing Finish/Recover remain the only
    /// retirement path once this exact attempt is no longer active.
    fn settle(&mut self,seq:u64,mode:&InteractiveAttemptReceipt,record:&TaskRecord,event:&OwnerTurnEvent)->Result<()>{
        let run=mode.run_id.as_str();
        let row=self.rows.get_mut(run).context("Interactive owner checkpoint missing")?;
        let actor=&row.checkpoint.actor;
        ensure!(row.retired.is_none()&&seq>row.sequence&&actor.task_id==mode.task_id&&actor.run_id==mode.run_id
            &&actor.project_id==mode.project_id&&actor.generation==mode.project_generation&&actor.mode_sha256==digest(mode)?
            &&record.task.id==actor.task_id&&record.task.status==TaskStatus::Running
            &&record.task.active_run.as_deref()==Some(run)&&record.timeline.last_run.as_deref()==Some(run),
            "Stale or retired interactive owner settlement");
        let next=match (event,&row.state){
            (OwnerTurnEvent::RejectedBeforeIntent{expected,request_id},OwnerTurnState::Claimed{claim})=>{
                ensure!(*expected==row.sequence&&request_id==&claim.request_id,"Stale owner claim refusal");
                OwnerTurnState::RejectedBeforeIntent{claim:claim.clone()}
            }
            (OwnerTurnEvent::Uncertain{expected,request_id},OwnerTurnState::Intent{claim})=>{
                ensure!(*expected==row.sequence&&request_id==&claim.request_id,"Stale owner intent uncertainty");
                OwnerTurnState::Uncertain{claim:claim.clone()}
            }
            _=>anyhow::bail!("Invalid or replayed interactive owner settlement"),
        };
        row.sequence=seq;row.state=next;Ok(())
    }

    /// Final receipt is a distinct replay-validated event, never inferred
    /// from HostAdmitted. Exact accepted lifecycle report and cumulative
    /// two-input budget must match the recorded mode and physical cursor.
    fn complete(&mut self,seq:u64,mode:&InteractiveAttemptReceipt,record:&TaskRecord,expected:u64,receipt:&FinalCompletion)->Result<()>{
        let row=self.rows.get_mut(&mode.run_id).context("Interactive owner row unavailable")?;
        let OwnerTurnState::HostAdmitted{claim,receipt:admission}=&row.state else{anyhow::bail!("Actual owner admission missing")};
        let prefix=self.prefixes.get(&mode.run_id).context("Interactive lifecycle prefix unavailable")?;
        let ExecutionMode::Interactive{limits}=&mode.execution else{anyhow::bail!("Interactive mode missing")};
        receipt.actor.validate(mode,record)?;
        ensure!(row.retired.is_none()&&row.final_completion.is_none()&&expected==row.sequence&&seq>expected
            &&receipt.actor==row.checkpoint.actor&&receipt.logical_id==claim.next_logical_id
            &&receipt.initial_turn==admission.physical_turn&&receipt.final_turn>=receipt.initial_turn
            &&receipt.final_turn-receipt.initial_turn+1==u64::from(receipt.provider_rounds)
            &&row.checkpoint.provider_rounds.checked_add(receipt.provider_rounds).is_some_and(|v|v<=limits.max_provider_rounds)
            &&row.checkpoint.tool_calls.checked_add(receipt.tool_calls).is_some_and(|v|v<=limits.max_tool_calls)
            &&row.checkpoint.bounded_bytes.checked_add(receipt.bounded_bytes).is_some_and(|v|v<=limits.max_bytes)
            &&receipt.bounded_bytes>0&&valid_digest(&receipt.transcript_sha256)
            &&prefix.completed&&prefix.pending_question.is_none()
            &&prefix.completion_sha256.as_deref()==Some(receipt.report_sha256.as_str())
            &&prefix.completion_output_sha256.as_deref()==Some(receipt.output_sha256.as_str()),
            "Interactive final completion differs from exact admission or lifecycle report");
        row.final_completion=Some((seq,receipt.clone()));row.sequence=seq;Ok(())
    }
    pub(in crate::study_scheduler) fn final_finish_matches(&self,run:&str,seq:u64,output:&str)->bool{
        self.rows.get(run).is_some_and(|row|row.retired.is_none()&&row.final_completion.as_ref().is_some_and(|(stamp,receipt)|
            stamp.checked_add(1)==Some(seq)&&row.sequence==*stamp&&receipt.output_sha256==format!("{:x}",Sha256::digest(output.as_bytes()))))
    }

    fn apply(&mut self,seq:u64,mode:&InteractiveAttemptReceipt,record:&TaskRecord,event:&OwnerTurnEvent,checklist_sha:&str,dependency_sha:&str)->Result<()>{
        let run=mode.run_id.as_str();
        let prefix=self.prefixes.get(run).context("Interactive lifecycle source missing")?;
        if let OwnerTurnEvent::AwaitingCheckpoint{receipt}=event{
            ensure!(!self.rows.contains_key(run)&&seq>mode.running_revision.checked_add(1).context("Mode revision overflow")?
                &&!self.logical_ids.contains(&receipt.completed_logical_id)&&!self.requests.contains(&receipt.completed_logical_id),"Interactive first checkpoint already recorded or stale");
            receipt.validate(mode,record,prefix,checklist_sha,dependency_sha)?;
            self.logical_ids.insert(receipt.completed_logical_id.clone());
            self.rows.insert(run.into(),OwnerTurnRecord{sequence:seq,checkpoint:receipt.clone(),state:OwnerTurnState::AwaitingCheckpoint,retired:None,final_completion:None});
            return Ok(())
        }
        let row=self.rows.get(run).context("Interactive owner checkpoint missing")?;
        ensure!(row.retired.is_none()&&seq>row.sequence,"Interactive owner turn already retired or stale");
        row.checkpoint.validate(mode,record,prefix,checklist_sha,dependency_sha)?;
        let state=match (event,&row.state){
            (OwnerTurnEvent::Claim{expected,claim},OwnerTurnState::AwaitingCheckpoint)=>{
                claim.validate(&row.checkpoint)?;
                ensure!(*expected==row.sequence&&!self.requests.contains(&claim.request_id)
                    &&!self.logical_ids.contains(&claim.next_logical_id)&&!self.requests.contains(&claim.next_logical_id)
                    &&!self.logical_ids.contains(&claim.request_id)&&claim.request_id!=mode.owner_review_nonce,
                    "Interactive owner Ready window or request already consumed");
                self.requests.insert(claim.request_id.clone());self.logical_ids.insert(claim.next_logical_id.clone());
                OwnerTurnState::Claimed{claim:claim.clone()}
            }
            (OwnerTurnEvent::Intent{expected,request_id,bound_wire_sha256},OwnerTurnState::Claimed{claim})=>{
                ensure!(*expected==row.sequence&&request_id==&claim.request_id&&bound_wire_sha256==&claim.bound_wire_sha256,
                    "Interactive owner exact intent changed");
                OwnerTurnState::Intent{claim:claim.clone()}
            }
            (OwnerTurnEvent::HostAdmitted{expected,receipt},OwnerTurnState::Intent{claim})=>{
                ensure!(*expected==row.sequence,"Stale owner intent");receipt.validate(&row.checkpoint,claim)?;
                OwnerTurnState::HostAdmitted{claim:claim.clone(),receipt:receipt.clone()}
            }
            _=>anyhow::bail!("Invalid or replayed interactive owner turn transition"),
        };
        let row=self.rows.get_mut(run).expect("verified owner turn");row.sequence=seq;row.state=state;
        Ok(())
    }
}
impl Projection{
    pub(in crate::study_scheduler) fn interactive_scope_commitments(&self,task:&str,run:&str)->Result<(String,String)>{
        let record=self.attempt(task,run)?;
        let checklist=self.todos.values().filter(|t|t.task_id==task).collect::<Vec<_>>();
        let deps=self.fences(task,true)?;
        ensure!(record.consumed==deps,"Interactive dependency result changed");
        Ok((digest(&checklist)?,digest(&deps)?))
    }
    pub(in crate::study_scheduler) fn apply_interactive_owner_turn(&mut self,seq:u64,task:&str,run:&str,event:&OwnerTurnEvent,current:bool,
        _owner:Option<&ControlledOwnerReview>)->Result<()>{
        // Generic current writes and all production writes remain disabled.
        // Controlled fixture accepts only the exact move-only reviewed batch.
        if current{
            #[cfg(not(test))]
            anyhow::bail!("Interactive owner continuation is not enabled");
            #[cfg(test)]
            ensure!(_owner.is_some_and(|owner|owner.authorizes(seq,task,run,event)),"Interactive owner continuation is not enabled");
        }
        let mode=self.interactive.receipts.get(run).context("Interactive attempt mode missing")?.clone();
        ensure!(mode.task_id==task&&!self.resident_task(task,true),"Interactive owner continuation scope changed");
        let record=self.attempt(task,run)?.clone();
        if let OwnerTurnEvent::FinalCompleted{expected,receipt}=event{
            ensure!(!self.unresolved_todos(task),"Incomplete owner checklist prevents interactive completion");
            let _=self.interactive_scope_commitments(task,run)?;
            return self.interactive.owner_turns.complete(seq,&mode,&record,*expected,receipt)
        }
        if matches!(event,OwnerTurnEvent::RejectedBeforeIntent{..}|OwnerTurnEvent::Uncertain{..}){
            // Dependency evaluation itself can fail after a claim. A refusal
            // or possible-send uncertainty must not require a fresh grant.
            return self.interactive.owner_turns.settle(seq,&mode,&record,event)
        }
        let (checklist_sha,dependency_sha)=self.interactive_scope_commitments(task,run)?;
        self.interactive.owner_turns.apply(seq,&mode,&record,event,&checklist_sha,&dependency_sha)
    }
}

#[cfg(test)]
pub(in crate::study_scheduler) fn mode_fingerprint(mode:&InteractiveAttemptReceipt)->Result<String>{digest(mode)}
