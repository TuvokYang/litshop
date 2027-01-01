//! Owner-side durable data handoff foundation, attached to the existing
//! hash-chained StudyStore scheduler_events transaction. It creates neither
//! scheduler claims nor ACP messages, tool permissions, review decisions,
//! scientific verification, or grants. No automatic replay or retry.
use super::*;
use crate::study_project::ReferenceStatus;
use litshop_core::identifier::normalize_doi;
use litshop_plugins::execution_result_guard::ResultGuard;

#[path="study_handoff_delivery.rs"]
mod delivery;
pub use delivery::*;
#[path="study_handoff_signal.rs"]
mod signal;
pub use signal::*;

pub const MAX_HANDOFFS:usize=1024;
pub const MAX_HANDOFF_ATTEMPTS:u8=3;
const MAX_TARGET_PENDING:usize=64;
const MAX_REFERENCES:usize=16;
const MAX_ARTIFACTS:usize=16;
const MAX_TODOS:usize=32;
const MAX_PAGE:usize=32;
const MAX_PAYLOAD:usize=24*1024;

#[derive(Clone,Debug,Eq,PartialEq,Serialize,Deserialize)]
#[serde(tag="kind",rename_all="snake_case",deny_unknown_fields)]
pub enum HandoffEndpoint{
    /// A source must have a real admitted attempt. A pending target may
    /// have no attempt; its exact pending revision is not a future session.
    Task{task_id:String,revision:u64,attempt_id:Option<String>},
    /// Main coordinator is its real project conversation, not a DAG task.
    Coordinator{conversation_id:String,revision:u64,session_epoch:String},
}
impl HandoffEndpoint{
    fn id(&self)->&str{match self{Self::Task{task_id,..}=>task_id,Self::Coordinator{conversation_id,..}=>conversation_id}}
    fn validate(&self)->Result<()>{
        match self{
            Self::Task{task_id,revision,attempt_id}=>ensure!(valid_id(task_id)&&*revision>0&&attempt_id.as_ref().is_none_or(|a|valid_id(a)),"Invalid task handoff endpoint"),
            Self::Coordinator{conversation_id,revision,session_epoch}=>ensure!(valid_id(conversation_id)&&*revision>0&&valid_id(session_epoch),"Invalid coordinator handoff endpoint"),
        }
        Ok(())
    }
}
#[derive(Clone,Copy,Debug,Eq,PartialEq,Serialize,Deserialize)]
#[serde(rename_all="snake_case")]
pub enum HandoffKind{Evidence,ExperimentPlan,Result,Verification,ReviewRequest,ReviewFeedback,PhaseReport}
#[derive(Clone,Debug,Eq,PartialEq,Serialize,Deserialize)]
#[serde(tag="kind",rename_all="snake_case",deny_unknown_fields)]
pub enum EvidenceLocator{PdfPage{page:u32},Section{title:String}}
#[derive(Clone,Debug,Eq,PartialEq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HandoffReference{
    pub reference_id:String,pub reference_generation:u64,pub unit_id:String,pub unit_revision:u64,
    pub status:ReferenceStatus,pub doi:Option<String>,pub locator:Option<EvidenceLocator>,
}
#[derive(Clone,Debug,Eq,PartialEq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HandoffArtifact{
    pub relative_path:String,pub sha256:String,
    // A reference to a version, not a permission or proof of file contents.
}
#[derive(Clone,Copy,Debug,Eq,PartialEq,Serialize,Deserialize)]
#[serde(rename_all="snake_case")]
pub enum VerificationCategory{LiteratureAuthenticity,CitationSupport,ExperimentReproduction,CodeReproduction}
#[derive(Clone,Copy,Debug,Eq,PartialEq,Serialize,Deserialize)]
#[serde(rename_all="snake_case")]
pub enum VerificationFindingOutcome{Supported,NotSupported,Inconclusive}
#[derive(Clone,Debug,Eq,PartialEq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VerificationFinding{
    pub category:VerificationCategory,pub outcome:VerificationFindingOutcome,pub summary:String,
    // Select the exact evidence references in this handoff. The finding is
    // an attributed claim; its scientific truth is not inferred by storage.
    pub reference_ids:Vec<String>,pub artifact_paths:Vec<String>,
}
#[derive(Clone,Debug,Eq,PartialEq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HandoffSubmission{
    /// Host-generated stable origin request UUID. Identical retries return
    /// the original journal ID; any changed payload with this key is denied.
    pub idempotency_key:String,
    pub source:HandoffEndpoint,pub target:HandoffEndpoint,pub kind:HandoffKind,
    pub summary:String,pub references:Vec<HandoffReference>,pub artifacts:Vec<HandoffArtifact>,
    pub remaining_todo_ids:Vec<String>,pub verification:Option<VerificationFinding>,
}
fn text_128(v:&str)->bool{
    !v.trim().is_empty()&&v.trim()==v&&v.chars().count()<=128&&!v.chars().any(char::is_control)
        &&!v.contains("file://")&&!v.contains("~/")&&!v.contains("\\\\")
        &&!v.split_whitespace().any(|x|x.starts_with('/'))
        &&!v.as_bytes().windows(3).any(|w|w[0].is_ascii_alphabetic()&&w[1]==b':'&&matches!(w[2],b'/'|b'\\'))
}
fn handoff_id(v:&str)->bool{valid_id(v)&&Uuid::parse_str(v).is_ok_and(|id|!id.is_nil())}
fn digest(v:&str)->bool{v.len()==64&&v.bytes().all(|b|b.is_ascii_digit()||matches!(b,b'a'..=b'f'))}
fn unique_strings<'a>(items:impl IntoIterator<Item=&'a str>)->bool{let mut seen=BTreeSet::new();items.into_iter().all(|x|seen.insert(x))}
impl HandoffSubmission{
    fn validate(&self)->Result<()>{
        ensure!(handoff_id(&self.idempotency_key)&&text_128(&self.summary),"Invalid handoff identity/summary");
        self.source.validate()?;self.target.validate()?;
        ensure!(self.source.id()!=self.target.id(),"Handoff cannot target its source");
        ensure!(self.references.len()<=MAX_REFERENCES&&self.artifacts.len()<=MAX_ARTIFACTS&&self.remaining_todo_ids.len()<=MAX_TODOS,"Handoff evidence exceeds bounds");
        ensure!(unique_strings(self.references.iter().map(|r|r.reference_id.as_str()))&&unique_strings(self.artifacts.iter().map(|a|a.relative_path.as_str()))&&unique_strings(self.remaining_todo_ids.iter().map(String::as_str)),"Duplicate handoff evidence identity");
        for r in &self.references{
            ensure!(valid_id(&r.reference_id)&&valid_id(&r.unit_id)&&r.reference_generation>0&&r.unit_revision>0,"Invalid retained reference identity");
            if let Some(doi)=&r.doi{ensure!(doi.len()<=512&&normalize_doi(doi).as_deref()==Some(doi.as_str()),"DOI must be normalized and bounded");}
            if let Some(locator)=&r.locator{match locator{
                EvidenceLocator::PdfPage{page}=>ensure!((1..=1_000_000).contains(page),"Invalid evidence page"),
                EvidenceLocator::Section{title}=>ensure!(text_128(title),"Invalid evidence section"),
            }}
        }
        for a in &self.artifacts{
            ensure!(digest(&a.sha256),"Invalid artifact version digest");
            crate::study_workspace::RelativePath::new(a.relative_path.clone())?;
        }
        ensure!(self.remaining_todo_ids.iter().all(|x|valid_id(x)),"Invalid handoff TODO identity");
        ensure!((self.kind==HandoffKind::Verification)==self.verification.is_some(),"Verification finding missing or misplaced");
        if let Some(v)=&self.verification{
            ensure!(text_128(&v.summary)&&v.reference_ids.len()<=MAX_REFERENCES&&v.artifact_paths.len()<=MAX_ARTIFACTS&&unique_strings(v.reference_ids.iter().map(String::as_str))&&unique_strings(v.artifact_paths.iter().map(String::as_str)),"Invalid verification finding");
            ensure!(v.reference_ids.iter().all(|id|self.references.iter().any(|r|r.reference_id==*id))&&v.artifact_paths.iter().all(|path|self.artifacts.iter().any(|a|a.relative_path==*path)),"Verification evidence is not in this handoff");
            match v.category{
                VerificationCategory::LiteratureAuthenticity=>ensure!(!v.reference_ids.is_empty(),"Literature verification requires reference evidence"),
                VerificationCategory::CitationSupport=>ensure!(!v.reference_ids.is_empty()&&v.reference_ids.iter().all(|id|self.references.iter().any(|r|r.reference_id==*id&&r.locator.is_some())),"Citation finding requires exact original locator"),
                VerificationCategory::ExperimentReproduction|VerificationCategory::CodeReproduction=>ensure!(!v.artifact_paths.is_empty(),"Reproduction finding requires artifact version reference"),
            }
        }
        ensure!(serde_json::to_vec(self)?.len()<=MAX_PAYLOAD,"Handoff payload exceeds size limit");Ok(())
    }
    pub(super) fn validate_replacement_references(&self,project:&ProjectSnapshot)->Result<()>{self.validate_references(project)}
    fn validate_references(&self,project:&ProjectSnapshot)->Result<()>{
        for r in &self.references{
            let current=project.references.iter().find(|v|v.id==r.reference_id).and_then(|v|v.current()).context("Reference not attached to this research record")?;
            // Even missing/detached evidence is retained as historical
            // metadata, with its actual status. This does not read its bytes.
            let doi=current.literature.doi.as_deref().and_then(normalize_doi);
            ensure!(current.generation==r.reference_generation&&current.status==r.status&&current.literature.unit_id==r.unit_id&&current.literature.revision==r.unit_revision&&doi==r.doi,"Handoff literature reference revision or identity differs");
        }
        Ok(())
    }
}
#[derive(Clone,Copy,Debug,Eq,PartialEq,Serialize,Deserialize)]
#[serde(rename_all="snake_case")]
pub enum HandoffResolution{AcknowledgedByHost,DefinitelyNotDelivered,Uncertain}
#[derive(Clone,Debug,Eq,PartialEq,Serialize,Deserialize)]
#[serde(tag="kind",rename_all="snake_case",deny_unknown_fields)]
pub enum HandoffState{
    Queued,Offered{offer_id:String},RetryPending,Exhausted,Acknowledged{offer_id:String},Uncertain{offer_id:String},
    ApiClaimed{claim:HandoffApiClaim},ApiAdmitted{claim:HandoffApiClaim,turn:u64},ApiUncertain{claim:HandoffApiClaim},
}
impl HandoffState{fn pending(&self)->bool{matches!(self,Self::Queued|Self::Offered{..}|Self::RetryPending)}}
#[derive(Clone,Debug,Eq,PartialEq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HandoffRecord{
    pub id:String,pub project_id:String,pub project_generation:u64,pub submission:HandoffSubmission,
    pub sequence:u64,pub revision:u64,pub created_ms:u64,pub updated_ms:u64,pub attempts:u8,pub state:HandoffState,
    #[serde(default,skip_serializing_if="Option::is_none")] pub route:Option<RoutedHandoffReceipt>,
}
#[derive(Clone,Debug,Eq,PartialEq)]
pub struct HandoffReceipt{pub id:String,pub sequence:u64,pub duplicate:bool}
/// Exact host consumer fence; acknowledges only journal handoff receipt, not
/// an ACP send, model acceptance, verified evidence, or permission.
#[derive(Clone,Debug,Eq,PartialEq)]
pub struct HandoffOffer{pub handoff_id:String,pub offer_id:String,pub revision:u64,pub attempt:u8}
#[derive(Clone,Debug,Eq,PartialEq)]
pub struct HandoffPage{pub records:Vec<HandoffRecord>,pub next_after:Option<u64>}

/// Bounded immutable metadata projection. The detail is resolved lazily
/// from its exact original enqueue event, not another copy of the payload.
#[derive(Clone,Debug,Eq,PartialEq,Serialize,Deserialize)]
pub struct HandoffProgressSummary{
    pub event_id:String,pub project_id:String,pub project_generation:u64,pub sequence:u64,pub revision:u64,
    pub source:HandoffEndpoint,pub target:HandoffEndpoint,pub kind:HandoffKind,pub summary:String,
    pub state:HandoffState,pub created_ms:u64,pub updated_ms:u64,pub attempts:u8,
    pub reference_count:u32,pub artifact_count:u32,pub todo_count:u32,pub payload_sha256:String,
    #[serde(default,skip_serializing_if="Option::is_none")] pub route:Option<RoutedHandoffReceipt>,
    /// Replay-derived owner attribution, never inferred from handoff text.
    #[serde(default,skip_serializing_if="Option::is_none")] pub owner_replacement:Option<ReplacementHandoffOrigin>,
}
impl HandoffProgressSummary{
    pub fn direction(&self,participant:&str)->Option<HandoffDirection>{
        if self.source.id()==participant{Some(HandoffDirection::Outgoing)}else if self.target.id()==participant{Some(HandoffDirection::Incoming)}else{None}
    }
    pub(super) fn matches_payload(&self,submission:&HandoffSubmission,route:&Option<RoutedHandoffReceipt>)->Result<bool>{
        Ok(self.source==submission.source&&self.target==submission.target&&self.kind==submission.kind&&self.summary==submission.summary
            &&self.reference_count==submission.references.len() as u32&&self.artifact_count==submission.artifacts.len() as u32
            &&self.todo_count==submission.remaining_todo_ids.len() as u32&&self.route==*route&&self.payload_sha256==signal::handoff_payload_digest(submission,route.as_ref())?)
    }
}
#[derive(Clone,Default)]
pub(super) struct HandoffProjection{
    records:BTreeMap<String,HandoffRecord>,keys:BTreeMap<String,String>,project_id:Option<String>,offers:BTreeSet<String>,
    delivery_requests:BTreeMap<String,delivery::DeliveryRequest>,
    reclaims:BTreeMap<String,ReclaimRecord>,
    signal_origins:BTreeMap<signal::SignalOriginKey,signal::RecordedSignalBatch>,
}
#[derive(Clone,Debug,Eq,PartialEq,Serialize,Deserialize)]
#[serde(tag="operation",rename_all="snake_case",deny_unknown_fields)]
pub(super) enum HandoffEvent{
    Enqueue{id:String,project_id:String,project_generation:u64,submission:HandoffSubmission,#[serde(default,skip_serializing_if="Option::is_none")]route:Option<RoutedHandoffReceipt>},
    Offer{id:String,expected:u64,offer_id:String},
    Resolve{id:String,expected:u64,offer_id:String,resolution:HandoffResolution},
    Delivery{ id:String, step:delivery::DeliveryEvent },
    Reclaim{ id:String, step:delivery::ReclaimEvent },
}
impl HandoffEvent{fn id(&self)->&str{match self{Self::Enqueue{id,..}|Self::Offer{id,..}|Self::Resolve{id,..}|Self::Delivery{id,..}|Self::Reclaim{id,..}=>id}}}
impl Projection{
    /// Replacement is not ordinary handoff retargeting. Refuse any existing
    /// unsettled handoff or reclaim involving the source to preserve history.
    pub(super) fn replacement_handoffs_clear(&self,id:&str)->Result<()>{
        ensure!(!self.handoffs.records.values().any(|r|(r.submission.source.id()==id||r.submission.target.id()==id)
            &&(r.state.pending()||matches!(r.state,HandoffState::ApiClaimed{..}))),"Replacement has unsettled handoff; explicit disposition required");
        ensure!(!self.handoffs.reclaims.values().any(|r|r.request.task_id==id&&r.superseded_by.is_none()&&matches!(r.state,ReclaimState::Requested|ReclaimState::Approved{..})),"Replacement has an undecided/unconsumed reclaim");Ok(())
    }
    pub(super) fn required_pending_replacement_handoff(&self,task:&str)->Result<Option<&str>>{
        let Some(replacement)=self.replacement_for_successor(task) else{return Ok(None)};
        let record=self.handoffs.records.get(&replacement.handoff_id).context("Replacement handoff missing")?;
        Ok(record.state.pending().then_some(record.id.as_str()))
    }
    pub(super) fn replacement_remaining_todos(&self,id:&str)->Vec<String>{
        self.todos.values().filter(|t|t.task_id==id&&matches!(t.status,TodoStatus::Pending|TodoStatus::Running)).map(|t|t.id.clone()).collect()
    }
    pub(super) fn check_replacement_handoff(&self,old:&str,attempt:&str,old_revision:u64,new:&str,new_revision:u64,id:&str,payload:&HandoffSubmission)->Result<()>{
        payload.validate()?;
        ensure!(handoff_id(id)&&payload.kind==HandoffKind::PhaseReport&&payload.verification.is_none()
            &&payload.source==(HandoffEndpoint::Task{task_id:old.to_owned(),revision:old_revision,attempt_id:Some(attempt.to_owned())})
            &&payload.target==(HandoffEndpoint::Task{task_id:new.to_owned(),revision:new_revision,attempt_id:None})
            &&payload.remaining_todo_ids==self.replacement_remaining_todos(old),"Replacement handoff source/target/checklist differs");
        self.validate_handoff_todos(&payload.source,&payload.remaining_todo_ids)
    }
    pub(super) fn insert_replacement_handoff(&mut self,seq:u64,project_id:&str,generation:u64,id:&str,payload:&HandoffSubmission)->Result<()>{
        ensure!(handoff_id(id)&&handoff_id(project_id)&&generation>0&&self.handoffs.project_id.as_ref().is_none_or(|p|p==project_id)
            &&!self.handoffs.records.contains_key(id)&&!self.handoffs.keys.contains_key(&payload.idempotency_key)&&self.handoffs.records.len()<MAX_HANDOFFS,"Replacement handoff ID or capacity invalid");
        let r=HandoffRecord{id:id.into(),project_id:project_id.into(),project_generation:generation,submission:payload.clone(),sequence:seq,revision:seq,
            created_ms:0,updated_ms:0,attempts:0,state:HandoffState::Queued,route:None};
        ensure!(self.validate_archived_replacement_source(&r)?,"Replacement provenance unavailable");
        self.validate_handoff_endpoint(&payload.target,project_id,generation,false,true)?;
        self.handoffs.project_id=Some(project_id.into());self.handoffs.keys.insert(payload.idempotency_key.clone(),id.into());self.handoffs.records.insert(id.into(),r);Ok(())
    }
    pub(super) fn observe_replacement_handoff(&mut self,id:&str,time:u64){if let Some(r)=self.handoffs.records.get_mut(id){r.created_ms=time;r.updated_ms=time;}}
    pub(super) fn validate_handoff_source_for_delivery(&self,r:&HandoffRecord)->Result<()>{
        if self.validate_archived_replacement_source(r)?{return Ok(())}
        self.validate_handoff_endpoint(&r.submission.source,&r.project_id,r.project_generation,true,false)
    }
    pub(super) fn pending_handoff_for_task_revision(&self,id:&str,revision:u64)->bool{
        self.handoffs.records.values().any(|r|matches!(&r.submission.target,HandoffEndpoint::Task{task_id,revision:rev,attempt_id:None} if task_id==id&&*rev==revision)&&r.state.pending())
    }
    pub(super) fn handoff_progress_summaries(&self)->Result<Vec<HandoffProgressSummary>>{
        let mut rows=self.handoffs.records.values().map(|r|Ok(HandoffProgressSummary{
            event_id:r.id.clone(),project_id:r.project_id.clone(),project_generation:r.project_generation,sequence:r.sequence,revision:r.revision,
            source:r.submission.source.clone(),target:r.submission.target.clone(),kind:r.submission.kind,summary:r.submission.summary.clone(),state:r.state.clone(),
            created_ms:r.created_ms,updated_ms:r.updated_ms,attempts:r.attempts,reference_count:r.submission.references.len() as u32,
            artifact_count:r.submission.artifacts.len() as u32,todo_count:r.submission.remaining_todo_ids.len() as u32,
            payload_sha256:signal::handoff_payload_digest(&r.submission,r.route.as_ref())?,route:r.route.clone(),
            owner_replacement:self.replacement_handoff_origin(&r.id),
        })).collect::<Result<Vec<_>>>()?;
        rows.sort_by_key(|r|r.sequence);Ok(rows)
    }
    fn validate_handoff_endpoint(&self,ep:&HandoffEndpoint,project_id:&str,generation:u64,source:bool,exact:bool)->Result<()>{
        match ep{
            HandoffEndpoint::Task{task_id,revision,attempt_id}=>{
                let r=self.task(task_id)?;let t=&r.task;
                ensure!(if exact{t.revision==*revision}else{t.revision>=*revision},"Handoff task revision changed");
                if let Some(route)=r.timeline.last_agent.as_ref().and_then(|a|a.role.as_ref()){
                    ensure!(route.project_id==project_id&&route.project_generation==generation,"Handoff task project generation changed");
                }
                if source{
                    ensure!(attempt_id.is_some()&&r.timeline.last_run==*attempt_id&&matches!(t.status,TaskStatus::Running|TaskStatus::Succeeded|TaskStatus::Failed),"Handoff source attempt is stale or unavailable");
                }else{
                    ensure!(exact&&matches!(t.status,TaskStatus::Pending|TaskStatus::Claimed|TaskStatus::Running)&&t.active_run==*attempt_id,"Handoff target attempt is stale or unavailable");
                }
            }
            HandoffEndpoint::Coordinator{conversation_id,revision,session_epoch}=>{
                let m=self.coordinator.main.as_ref().context("Main coordinator missing")?;
                let actor=m.actor.as_ref().context("Main coordinator actor missing")?;
                ensure!(m.conversation_id==*conversation_id&&m.project_id==project_id&&actor.project_generation==generation&&actor.session_epoch==*session_epoch
                    &&if exact{m.revision==*revision&&m.phase==CoordinatorPhase::RecordedActive}else{m.revision>=*revision&&matches!(m.phase,CoordinatorPhase::RecordedActive|CoordinatorPhase::Closed)},
                    "Handoff coordinator identity or revision changed");
            }
        }
        Ok(())
    }
    fn validate_handoff_todos(&self,source:&HandoffEndpoint,ids:&[String])->Result<()>{
        for id in ids{
            match source{
                HandoffEndpoint::Task{task_id,..}=>{let todo=self.todos.get(id).context("Handoff TODO missing")?;ensure!(todo.task_id==*task_id&&matches!(todo.status,TodoStatus::Pending|TodoStatus::Running),"Handoff TODO is not unresolved work for this task");}
                HandoffEndpoint::Coordinator{..}=>{let todo=self.coordinator.main.as_ref().and_then(|m|m.checklist.get(id)).context("Handoff main TODO missing")?;ensure!(matches!(todo.status,TodoStatus::Pending|TodoStatus::Running),"Handoff main TODO is not unresolved");}
            }
        }
        Ok(())
    }
    pub(super) fn apply_handoff(&mut self,seq:u64,event:&HandoffEvent,current:bool)->Result<()>{
        match event{
            HandoffEvent::Delivery{id,step}=>self.apply_delivery(seq,id,step)?,
            HandoffEvent::Reclaim{id,step}=>self.apply_reclaim(seq,id,step,current)?,
            HandoffEvent::Enqueue{id,project_id,project_generation,submission,route}=>{
                submission.validate()?;
                ensure!(!self.resident_task(submission.source.id(),current)&&!self.resident_task(submission.target.id(),current),"Dedicated resident uses its exact reviewed validation lane, not ordinary handoff execution");
                ensure!(handoff_id(id)&&handoff_id(project_id)&&*project_generation>0&&self.handoffs.project_id.as_ref().is_none_or(|x|x==project_id)&&!self.handoffs.records.contains_key(id)&&!self.handoffs.keys.contains_key(&submission.idempotency_key)&&self.handoffs.records.len()<MAX_HANDOFFS,"Invalid/replayed or excessive handoff");
                self.validate_handoff_endpoint(&submission.source,project_id,*project_generation,true,true)?;
                self.validate_handoff_endpoint(&submission.target,project_id,*project_generation,false,true)?;
                self.validate_handoff_todos(&submission.source,&submission.remaining_todo_ids)?;
                if let Some(provenance)=route{
                    self.validate_routed_signal(project_id,*project_generation,submission,provenance,false)?;
                    // New enqueue must match the target's explicit saved pin
                    // at the sole journal commit boundary. Existing histories
                    // remain readable even if older versions recorded a
                    // now-undeliverable route; never silently rewrite them.
                    if current{if let Some(pin)=self.task(&provenance.route.target_task)?.graph_pin.as_ref(){
                        ensure!(pin.project_id==*project_id&&pin.project_generation==*project_generation,"Signal target project pin changed");
                        provenance.route.validate_target_config(&pin.graph)?;
                    }}
                    self.record_signal_origin(id,provenance)?;
                }
                ensure!(self.handoffs.records.values().filter(|r|r.project_generation==*project_generation&&r.submission.target==submission.target&&r.state.pending()).count()<MAX_TARGET_PENDING,"Handoff inbox full");
                self.handoffs.project_id=Some(project_id.clone());self.handoffs.keys.insert(submission.idempotency_key.clone(),id.clone());
                self.handoffs.records.insert(id.clone(),HandoffRecord{id:id.clone(),project_id:project_id.clone(),project_generation:*project_generation,submission:submission.clone(),sequence:seq,revision:seq,created_ms:0,updated_ms:0,attempts:0,state:HandoffState::Queued,route:route.clone()});
            }
            HandoffEvent::Offer{id,expected,offer_id}=>{
                let r=self.handoffs.records.get(id).context("Handoff missing")?;
                ensure!(r.route.is_none()&&self.replacement_for_handoff(id).is_none()&&r.revision==*expected&&handoff_id(offer_id)&&!self.handoffs.offers.contains(offer_id)&&r.attempts<MAX_HANDOFF_ATTEMPTS&&matches!(r.state,HandoffState::Queued|HandoffState::RetryPending),"Stale, already offered, or exhausted handoff");
                self.validate_handoff_endpoint(&r.submission.source,&r.project_id,r.project_generation,true,false)?;
                self.validate_handoff_endpoint(&r.submission.target,&r.project_id,r.project_generation,false,true)?;
                let r=self.handoffs.records.get_mut(id).unwrap();r.attempts+=1;r.revision=seq;r.state=HandoffState::Offered{offer_id:offer_id.clone()};self.handoffs.offers.insert(offer_id.clone());
            }
            HandoffEvent::Resolve{id,expected,offer_id,resolution}=>{
                let r=self.handoffs.records.get(id).context("Handoff missing")?;
                ensure!(r.revision==*expected&&matches!(&r.state,HandoffState::Offered{offer_id:active} if active==offer_id),"Stale or replayed handoff offer");
                self.validate_handoff_endpoint(&r.submission.source,&r.project_id,r.project_generation,true,false)?;
                self.validate_handoff_endpoint(&r.submission.target,&r.project_id,r.project_generation,false,true)?;
                let r=self.handoffs.records.get_mut(id).unwrap();r.revision=seq;r.state=match resolution{
                    HandoffResolution::AcknowledgedByHost=>HandoffState::Acknowledged{offer_id:offer_id.clone()},
                    HandoffResolution::DefinitelyNotDelivered if r.attempts<MAX_HANDOFF_ATTEMPTS=>HandoffState::RetryPending,
                    HandoffResolution::DefinitelyNotDelivered=>HandoffState::Exhausted,
                    HandoffResolution::Uncertain=>HandoffState::Uncertain{offer_id:offer_id.clone()},
                };
            }
        }
        Ok(())
    }
    pub(super) fn observe_handoff(&mut self,event:&HandoffEvent,time:u64){
        if let HandoffEvent::Reclaim{id,step}=event { self.observe_reclaim(id,step,time); return; }
        if let Some(r)=self.handoffs.records.get_mut(event.id()){if matches!(event,HandoffEvent::Enqueue{..}){r.created_ms=time;}r.updated_ms=time;}
    }
}
impl StudyStore{
    fn handoff_scope(&self,project:&StudyProject,snapshot:&ProjectSnapshot)->Result<()>{
        self.healthy()?;ensure!(self.root==project.root().join("schedule")&&valid_id(&snapshot.id)&&snapshot.generation>0&&self.state.handoffs.project_id.as_ref().is_none_or(|x|x==&snapshot.id),"Handoff belongs to a different research schedule");Ok(())
    }
    fn current_handoff(&self,snapshot:&ProjectSnapshot,id:&str)->Result<&HandoffRecord>{
        let r=self.state.handoffs.records.get(id).context("Handoff missing")?;
        ensure!(r.project_id==snapshot.id&&r.project_generation==snapshot.generation,"Handoff project generation changed");Ok(r)
    }
    /// The caller is the reviewed owner-side journal adapter. It must supply
    /// the host's actual active result guard; no tool grants or model calls.
    pub fn enqueue_handoff(&mut self,project:&StudyProject,snapshot:&ProjectSnapshot,submission:HandoffSubmission,result_guard:&ResultGuard,guard:&dyn Fn()->bool)->Result<HandoffReceipt>{
        self.handoff_scope(project,snapshot)?;
        submission.validate()?;submission.validate_references(snapshot)?;
        let payload=serde_json::to_value(&submission)?;result_guard.check_json(&payload)?;
        let current=||guard()&&result_guard.check_json(&payload).is_ok();
        project.try_with_reviewed_snapshot(snapshot,||{
            ensure!(current(),"Handoff review revoked");
            if let Some(id)=self.state.handoffs.keys.get(&submission.idempotency_key){
                let old=self.current_handoff(snapshot,id)?;
                ensure!(old.route.is_none()&&old.submission==submission,"Idempotency key reused with a different handoff");return Ok(HandoffReceipt{id:id.clone(),sequence:old.sequence,duplicate:true})
            }
            let id=new_id();
            self.append_guarded(vec![Action::Handoff{operation:HandoffEvent::Enqueue{id:id.clone(),project_id:snapshot.id.clone(),project_generation:snapshot.generation,submission,route:None}}],&current)?;
            Ok(HandoffReceipt{id,sequence:self.head.seq,duplicate:false})
        })
    }
    pub fn offer_handoff(&mut self,project:&StudyProject,snapshot:&ProjectSnapshot,id:&str,expected:u64,result_guard:&ResultGuard,guard:&dyn Fn()->bool)->Result<HandoffOffer>{
        self.handoff_scope(project,snapshot)?;
        let record=self.current_handoff(snapshot,id)?;
        record.submission.validate_references(snapshot)?;
        let payload=serde_json::to_value(&record.submission)?;result_guard.check_json(&payload)?;
        let current=||guard()&&result_guard.check_json(&payload).is_ok();
        let offer_id=new_id();
        project.try_with_reviewed_snapshot(snapshot,||{
            self.append_guarded(vec![Action::Handoff{operation:HandoffEvent::Offer{id:id.into(),expected,offer_id:offer_id.clone()}}],&current)?;
            let r=self.current_handoff(snapshot,id)?;
            Ok(HandoffOffer{handoff_id:id.into(),offer_id,revision:r.revision,attempt:r.attempts})
        })
    }
    pub fn resolve_handoff(&mut self,project:&StudyProject,snapshot:&ProjectSnapshot,offer:&HandoffOffer,resolution:HandoffResolution,guard:&dyn Fn()->bool)->Result<()>{
        self.handoff_scope(project,snapshot)?;
        let r=self.current_handoff(snapshot,&offer.handoff_id)?;ensure!(r.attempts==offer.attempt,"Handoff attempt changed");
        project.try_with_reviewed_snapshot(snapshot,||self.append_guarded(vec![Action::Handoff{operation:HandoffEvent::Resolve{id:offer.handoff_id.clone(),expected:offer.revision,offer_id:offer.offer_id.clone(),resolution}}],guard))
    }
    /// Local owner inspection, including stale historical generations. The
    /// page never claims a current delivery; exact offer operations recheck
    /// project generation, source lineage, target revision and active guard.
    pub fn handoff_page(&self,project:&StudyProject,snapshot:&ProjectSnapshot,target:&str,after:u64,limit:usize,result_guard:&ResultGuard,guard:&dyn Fn()->bool)->Result<HandoffPage>{
        self.handoff_scope(project,snapshot)?;ensure!(valid_id(target)&&(1..=MAX_PAGE).contains(&limit),"Invalid handoff page");
        project.try_with_reviewed_snapshot(snapshot,||{
            ensure!(guard(),"Handoff read revoked");
            let mut rows=self.state.handoffs.records.values().filter(|r|r.project_id==snapshot.id&&r.submission.target.id()==target&&r.sequence>after).collect::<Vec<_>>();rows.sort_by_key(|r|r.sequence);
            let more=rows.len()>limit;rows.truncate(limit);
            let records=rows.into_iter().map(|r|{result_guard.check_json(&serde_json::to_value(r)?)?;Ok(r.clone())}).collect::<Result<Vec<_>>>()?;
            ensure!(guard(),"Handoff read revoked");
            let next_after=if more{records.last().map(|r|r.sequence)}else{None};Ok(HandoffPage{records,next_after})
        })
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    use crate::study_project::LiteratureSnapshot;
    struct Fixture{_temp:tempfile::TempDir,project:StudyProject,snapshot:ProjectSnapshot,store:StudyStore,source:String,target:String,run:String}
    fn task(store:&StudyStore,id:&str)->StudyTask{store.snapshot().unwrap().tasks.into_iter().find(|t|t.id==id).unwrap()}
    fn spec(title:&str)->TaskSpec{TaskSpec{prompt_config:None,title:title.into(),prompt:"Synthetic assignment".into(),dependencies:vec![],parent_id:None}}
    fn fixture()->Result<Fixture>{
        let temp=tempfile::tempdir()?;let library=temp.path().join("library");fs::create_dir(&library)?;
        let project=StudyProject::create(&temp.path().join("projects"),&library,"Handoff study","")?;
        let snapshot=project.snapshot()?;let control=project.root().join("schedule");fs::create_dir(&control)?;
        let mut store=StudyStore::create(&control,"Handoff study","")?;let source=store.add_task(spec("Source"))?;let target=store.add_task(spec("Target"))?;
        let claim=store.claim_ready(1,&BTreeMap::from([(source.clone(),task(&store,&source).revision)]))?.remove(0);
        store.mark_running(&source,&claim.run_id)?;
        Ok(Fixture{_temp:temp,project,snapshot,store,source,target,run:claim.run_id})
    }
    fn submission(f:&Fixture)->HandoffSubmission{
        HandoffSubmission{idempotency_key:new_id(),
            source:HandoffEndpoint::Task{task_id:f.source.clone(),revision:task(&f.store,&f.source).revision,attempt_id:Some(f.run.clone())},
            target:HandoffEndpoint::Task{task_id:f.target.clone(),revision:task(&f.store,&f.target).revision,attempt_id:None},
            kind:HandoffKind::Evidence,summary:"研究证据已整理，待核对".into(),references:vec![],
            artifacts:vec![HandoffArtifact{relative_path:"reports/evidence.md".into(),sha256:"a".repeat(64)}],remaining_todo_ids:vec![],verification:None}
    }
    fn page(f:&Fixture,guard:&ResultGuard)->Result<HandoffPage>{f.store.handoff_page(&f.project,&f.snapshot,&f.target,0,32,guard,&||true)}
    #[test]
    fn handoff_sqlite_identity_ack_and_durable_replay()->Result<()>{
        let mut f=fixture()?;let guard=ResultGuard::default();let s=submission(&f);
        let source_before=task(&f.store,&f.source);let target_before=task(&f.store,&f.target);
        let receipt=f.store.enqueue_handoff(&f.project,&f.snapshot,s.clone(),&guard,&||true)?;
        let dup=f.store.enqueue_handoff(&f.project,&f.snapshot,s.clone(),&guard,&||true)?;
        assert_eq!(dup.id,receipt.id);assert_eq!(dup.sequence,receipt.sequence);assert!(dup.duplicate);
        let mut conflict=s.clone();conflict.summary="Different payload".into();
        assert!(f.store.enqueue_handoff(&f.project,&f.snapshot,conflict,&guard,&||true).is_err());
        assert_eq!(task(&f.store,&f.source),source_before);assert_eq!(task(&f.store,&f.target),target_before);
        assert_eq!(page(&f,&guard)?.records.len(),1);assert_eq!(f.store.snapshot()?.revision,receipt.sequence);
        // A source may finish after its durable handoff, but a subsequent
        // retry/new attempt must not silently replace the actual lineage.
        f.store.finish(&f.source,&f.run,TaskStatus::Succeeded,"Synthetic report")?;
        let offer=f.store.offer_handoff(&f.project,&f.snapshot,&receipt.id,receipt.sequence,&guard,&||true)?;
        assert_eq!(offer.attempt,1);
        assert!(f.store.offer_handoff(&f.project,&f.snapshot,&receipt.id,receipt.sequence,&guard,&||true).is_err());
        f.store.resolve_handoff(&f.project,&f.snapshot,&offer,HandoffResolution::AcknowledgedByHost,&||true)?;
        assert!(f.store.resolve_handoff(&f.project,&f.snapshot,&offer,HandoffResolution::AcknowledgedByHost,&||true).is_err());
        let target=task(&f.store,&f.target);assert_eq!(target,target_before);
        let rows=page(&f,&guard)?.records;assert_eq!(rows.len(),1);let row=&rows[0];assert!(row.created_ms>0&&row.updated_ms>=row.created_ms);
        assert_eq!(row.state,HandoffState::Acknowledged{offer_id:offer.offer_id});assert!(row.revision>row.sequence);
        let events=f.store.history(0,100)?;
        assert_eq!(events.iter().filter(|e|e.kind=="handoff").count(),3);
        let control=f.project.root().join("schedule");
        let Fixture{_temp,project,snapshot,store,source:_,target:target_id,run:_}=f;drop(store);
        let reopened=StudyStore::open(&control)?;
        assert_eq!(reopened.handoff_page(&project,&snapshot,&target_id,0,32,&guard,&||true)?.records,rows);
        assert_eq!(task(&reopened,&target_id),target);
        // The actual SQLite scheduler head, not a separate handoff DB.
        assert!(control.join(DB).is_file());assert!(!control.join("handoff.sqlite3").exists());
        Ok(())
    }
    #[test]
    fn handoff_sqlite_bounded_retry_uncertain_and_stale_fences()->Result<()>{
        let mut f=fixture()?;let guard=ResultGuard::default();let s=submission(&f);
        let receipt=f.store.enqueue_handoff(&f.project,&f.snapshot,s.clone(),&guard,&||true)?;
        let mut revision=receipt.sequence;
        for expected in 1..=MAX_HANDOFF_ATTEMPTS{
            let o=f.store.offer_handoff(&f.project,&f.snapshot,&receipt.id,revision,&guard,&||true)?;assert_eq!(o.attempt,expected);
            assert!(f.store.resolve_handoff(&f.project,&f.snapshot,&o,HandoffResolution::DefinitelyNotDelivered,&||false).is_err());
            f.store.resolve_handoff(&f.project,&f.snapshot,&o,HandoffResolution::DefinitelyNotDelivered,&||true)?;
            let r=page(&f,&guard)?.records.remove(0);revision=r.revision;assert_eq!(r.attempts,expected);
            assert_eq!(r.state,if expected<MAX_HANDOFF_ATTEMPTS{HandoffState::RetryPending}else{HandoffState::Exhausted});
        }
        assert!(f.store.offer_handoff(&f.project,&f.snapshot,&receipt.id,revision,&guard,&||true).is_err());
        let mut next=s.clone();next.idempotency_key=new_id();
        let r2=f.store.enqueue_handoff(&f.project,&f.snapshot,next.clone(),&guard,&||true)?;
        let offer=f.store.offer_handoff(&f.project,&f.snapshot,&r2.id,r2.sequence,&guard,&||true)?;
        f.store.resolve_handoff(&f.project,&f.snapshot,&offer,HandoffResolution::Uncertain,&||true)?;
        let row=page(&f,&guard)?.records.into_iter().find(|r|r.id==r2.id).unwrap();
        assert!(matches!(row.state,HandoffState::Uncertain{..}));
        assert!(f.store.offer_handoff(&f.project,&f.snapshot,&r2.id,row.revision,&guard,&||true).is_err());
        // Exact pending target revision changed; old events cannot be
        // rebound to a newly admitted task, even if their ID stays stable.
        let mut third=next.clone();third.idempotency_key=new_id();
        let r3=f.store.enqueue_handoff(&f.project,&f.snapshot,third.clone(),&guard,&||true)?;
        f.store.save_owner_prompt(&f.project,&f.snapshot,&f.target,task(&f.store,&f.target).revision,"New owner assignment",&||true)?;
        let head=f.store.snapshot()?.revision;
        assert!(f.store.offer_handoff(&f.project,&f.snapshot,&r3.id,r3.sequence,&guard,&||true).is_err());
        assert_eq!(f.store.snapshot()?.revision,head);
        f.snapshot=f.project.update_metadata(f.snapshot.generation,"Changed research","")?;
        assert!(f.store.offer_handoff(&f.project,&f.snapshot,&r3.id,r3.sequence,&guard,&||true).is_err());
        assert_eq!(page(&f,&guard)?.records.len(),3); // stale historical evidence is not deleted
        Ok(())
    }
    #[test]
    fn handoff_sqlite_offered_crash_has_no_automatic_replay()->Result<()>{
        let mut f=fixture()?;let guard=ResultGuard::default();
        let s=submission(&f);let receipt=f.store.enqueue_handoff(&f.project,&f.snapshot,s,&guard,&||true)?;
        f.store.finish(&f.source,&f.run,TaskStatus::Succeeded,"Synthetic evidence")?;
        let o=f.store.offer_handoff(&f.project,&f.snapshot,&receipt.id,receipt.sequence,&guard,&||true)?;
        let rows=page(&f,&guard)?.records;
        let control=f.project.root().join("schedule");let Fixture{_temp,project,snapshot,store,source:_,target,run:_}=f;drop(store);
        let mut reopened=StudyStore::open(&control)?;
        assert_eq!(reopened.handoff_page(&project,&snapshot,&target,0,32,&guard,&||true)?.records,rows);
        assert!(reopened.offer_handoff(&project,&snapshot,&receipt.id,o.revision,&guard,&||true).is_err());
        reopened.resolve_handoff(&project,&snapshot,&o,HandoffResolution::Uncertain,&||true)?;
        let row=reopened.handoff_page(&project,&snapshot,&target,0,32,&guard,&||true)?.records.remove(0);
        assert!(matches!(row.state,HandoffState::Uncertain{..}));
        assert!(reopened.offer_handoff(&project,&snapshot,&receipt.id,row.revision,&guard,&||true).is_err());
        Ok(())
    }
    #[test]
    fn handoff_sqlite_api_batch_exact_identity_and_dual_history()->Result<()>{
        let mut f=fixture()?;let guard=ResultGuard::default();
        let s=submission(&f);let id=f.store.enqueue_handoff(&f.project,&f.snapshot,s,&guard,&||true)?.id;
        let mut s2=submission(&f);s2.summary="Second evidence".into();
        let id2=f.store.enqueue_handoff(&f.project,&f.snapshot,s2,&guard,&||true)?.id;
        let pending=task(&f.store,&f.target).revision;
        let batch=f.store.prepare_handoff_delivery(&f.project,&f.snapshot,&f.target,pending,&[id2.clone(),id.clone()],&guard,&||true)?;
        assert_eq!(batch.items()[0].event_id,id);
        f.store.finish(&f.source,&f.run,TaskStatus::Succeeded,"Synthetic evidence")?;
        let admitted=f.store.claim_ready(1,&BTreeMap::from([(f.target.clone(),pending)]))?.remove(0);
        f.store.mark_running(&f.target,&admitted.run_id)?;
        let recipient=HandoffApiRecipient{task_id:f.target.clone(),pending_revision:pending,task_revision:task(&f.store,&f.target).revision,attempt_id:admitted.run_id.clone(),session_epoch:new_id()};
        let request_id=new_id();
        // Journal fixture, not actual ACP/provider admission proof.
        let claim=f.store.claim_reviewed_handoff_delivery(&f.project,&f.snapshot,batch,recipient.clone(),request_id.clone(),&guard,&||true)?;
        let claims=claim.claims().cloned().collect::<Vec<_>>();assert_eq!(claims.len(),2);assert_eq!(claims[0].request_id,request_id);
        let offered_revision=page(&f,&guard)?.records[0].revision;
        assert!(f.store.offer_handoff(&f.project,&f.snapshot,&id,offered_revision,&guard,&||true).is_err());
        f.store.resolve_handoff_delivery(&f.project,&f.snapshot,claim,Some(1),&||true)?;
        f.store.finish(&f.target,&admitted.run_id,TaskStatus::Succeeded,"Synthetic receipt")?;
        let src=f.store.handoff_history_page(&f.project,&f.snapshot,&f.source,0,32,&guard,&||true)?;
        let dst=f.store.handoff_history_page(&f.project,&f.snapshot,&f.target,0,32,&guard,&||true)?;
        assert_eq!(src.records.len(),2);assert_eq!(dst.records.len(),2);
        for (a,b) in src.records.iter().zip(&dst.records){
            assert_eq!(a.direction,HandoffDirection::Outgoing);assert_eq!(b.direction,HandoffDirection::Incoming);assert_eq!(a.record,b.record);
            assert!(matches!(a.record.state,HandoffState::ApiAdmitted{turn:1,..}));
        }
        assert_eq!(f.store.history(0,100)?.iter().filter(|e|e.kind=="handoff").count(),6);
        let control=f.project.root().join("schedule");let Fixture{_temp,project,snapshot,store,source,target,run:_}=f;drop(store);
        let reopened=StudyStore::open(&control)?;
        assert_eq!(reopened.handoff_history_page(&project,&snapshot,&source,0,32,&guard,&||true)?,src);
        assert_eq!(reopened.handoff_history_page(&project,&snapshot,&target,0,32,&guard,&||true)?,dst);
        Ok(())
    }
    #[test]
    fn handoff_sqlite_api_batch_stale_attempt_and_crash_no_replay()->Result<()>{
        let mut f=fixture()?;let guard=ResultGuard::default();
        let s=submission(&f);let id=f.store.enqueue_handoff(&f.project,&f.snapshot,s,&guard,&||true)?.id;
        let pending=task(&f.store,&f.target).revision;
        let prepare=|f:&Fixture|f.store.prepare_handoff_delivery(&f.project,&f.snapshot,&f.target,pending,&[id.clone()],&guard,&||true);
        let batch=prepare(&f)?;let wrong_batch=prepare(&f)?;
        f.store.finish(&f.source,&f.run,TaskStatus::Succeeded,"Evidence")?;
        let admitted=f.store.claim_ready(1,&BTreeMap::from([(f.target.clone(),pending)]))?.remove(0);f.store.mark_running(&f.target,&admitted.run_id)?;
        let recipient=HandoffApiRecipient{task_id:f.target.clone(),pending_revision:pending,task_revision:task(&f.store,&f.target).revision,attempt_id:admitted.run_id.clone(),session_epoch:new_id()};
        let mut wrong=recipient.clone();wrong.attempt_id=new_id();let head=f.store.snapshot()?.revision;
        assert!(f.store.claim_reviewed_handoff_delivery(&f.project,&f.snapshot,wrong_batch,wrong,new_id(),&guard,&||true).is_err());assert_eq!(f.store.snapshot()?.revision,head);
        let claim=f.store.claim_reviewed_handoff_delivery(&f.project,&f.snapshot,batch,recipient,new_id(),&guard,&||true)?;
        // Simulate crash before transport admission; old claim is retained.
        drop(claim);let control=f.project.root().join("schedule");
        let Fixture{_temp,project,snapshot,store,source:_,target,run:_}=f;drop(store);
        let mut reopened=StudyStore::open(&control)?;
        let row=reopened.handoff_page(&project,&snapshot,&target,0,32,&guard,&||true)?.records.remove(0);
        assert!(matches!(row.state,HandoffState::ApiClaimed{..}));
        assert!(reopened.offer_handoff(&project,&snapshot,&id,row.revision,&guard,&||true).is_err());
        assert_eq!(task(&reopened,&target).status,TaskStatus::Interrupted);Ok(())
    }
    #[test]
    fn reclaim_consume_once_expiry_live_actor_and_retry_atomic()->Result<()>{
        let mut f=fixture()?;let guard=ResultGuard::default();
        f.store.finish(&f.source,&f.run,TaskStatus::Succeeded,"Archived work")?;
        let old=task(&f.store,&f.source);
        let agent=AttemptAgentReceipt{prompt_graph:None,profile_id:"synthetic".into(),profile_revision:1,profile_name:"Synthetic".into(),executable_sha256:"a".repeat(64),prompt_sha256:"b".repeat(64),
            role:Some(AttemptRoleReceipt{project_id:f.snapshot.id.clone(),project_generation:f.snapshot.generation,binding_id:new_id(),binding_revision:1,role:crate::study_project::StudyAgentRole::Coordinator,name:"Coordinator".into()})};
        let actor=CoordinatorActor{project_id:f.snapshot.id.clone(),project_generation:f.snapshot.generation,conversation_id:new_id(),session_epoch:new_id(),agent:agent.clone()};
        f.store.append(vec![Action::Coordinator{operation:CoordinatorEvent::Reserve{project:f.snapshot.id.clone(),conversation:actor.conversation_id.clone(),expected:None,agent,auxiliary_fingerprint:None}}])?;
        let m=f.store.coordinator_progress()?.unwrap();
        f.store.append(vec![Action::Coordinator{operation:CoordinatorEvent::Activate{expected:m.revision,actor:actor.clone()}}])?;
        let m=f.store.coordinator_progress()?.unwrap();
        let request=ReclaimRequest{request_id:new_id(),task_id:f.source.clone(),terminal_revision:old.revision,terminal_attempt_id:f.run.clone(),
            manual_session_epoch:new_id(),coordinator:HandoffEndpoint::Coordinator{conversation_id:actor.conversation_id.clone(),revision:m.revision,session_epoch:actor.session_epoch.clone()},reason:"Review prior result".into()};
        let requested=f.store.request_task_reclaim(&f.project,&f.snapshot,request.clone(),&guard,&||true)?;
        let accepted=CoordinatorControl{actor:actor.clone(),turn:1,request_id:new_id(),native:Some(CoordinatorNativeReceipt{logical_id:new_id(),permit_sequence:1,call_sha256:"a".repeat(64)}),xml:None};
        let approved=f.store.decide_task_reclaim(&f.project,&f.snapshot,&request.request_id,requested.revision,m.revision,accepted,true,"Allow new review".into(),&guard,&||true)?;
        let source=crate::agent_chat_catalog::ManualTaskSource{project_id:f.snapshot.id.clone(),project_generation:f.snapshot.generation,task_id:f.source.clone(),task_revision:old.revision,status:old.status,
            attempt_id:Some(f.run.clone()),attempt_claim_revision:Some(old.revision-2),source_epoch:None};
        // Synthetic journal fixture: native wrapper separately verifies a
        // real manual epoch and live Coordinator SessionManager.
        let mut other=actor.clone();other.session_epoch=new_id();
        let mut substituted=approved.clone();substituted.updated_ms+=1;
        let before=f.store.snapshot()?;
        assert!(f.store.consume_reviewed_task_reclaim(&f.project,&f.snapshot,&approved,&source,&new_id(),&actor,&guard,&||true).is_err());
        assert!(f.store.consume_reviewed_task_reclaim(&f.project,&f.snapshot,&approved,&source,&request.manual_session_epoch,&other,&guard,&||true).is_err());
        assert!(f.store.consume_reviewed_task_reclaim(&f.project,&f.snapshot,&substituted,&source,&request.manual_session_epoch,&actor,&guard,&||true).is_err());
        assert!(f.store.consume_reviewed_task_reclaim(&f.project,&f.snapshot,&approved,&source,&request.manual_session_epoch,&actor,&guard,&||false).is_err());
        assert_eq!(f.store.snapshot()?,before);
        let expired=ReclaimEvent::Consume{expected:approved.revision,coordinator_revision:m.revision,coordinator_epoch:actor.session_epoch.clone(),
            manual_session_epoch:request.manual_session_epoch.clone(),consumed_ms:approved.updated_ms+300_001,pending_revision:before.revision+2};
        assert!(f.store.append(vec![Action::Handoff{operation:HandoffEvent::Reclaim{id:request.request_id.clone(),step:expired}}]).is_err());
        assert_eq!(f.store.snapshot()?,before);
        // New actual manual epoch can make an explicit fresh request under
        // the *same* Coordinator. Preserve prior approval evidence and
        // durably supersede it rather than leaving a permanent lock.
        let mut request2=request.clone();request2.request_id=new_id();request2.manual_session_epoch=new_id();
        let r2=f.store.request_task_reclaim(&f.project,&f.snapshot,request2.clone(),&guard,&||true)?;
        let old_receipt=f.store.task_reclaim_history(&f.project,&f.snapshot,&f.source,&guard,&||true)?.remove(0);
        assert_eq!(old_receipt.superseded_by.as_deref(),Some(request2.request_id.as_str()));
        assert_eq!(old_receipt.state,approved.state);
        assert_eq!(old_receipt.revision,approved.revision);
        assert!(f.store.consume_reviewed_task_reclaim(&f.project,&f.snapshot,&old_receipt,&source,&request.manual_session_epoch,&actor,&guard,&||true).is_err());
        let approved=f.store.decide_task_reclaim(&f.project,&f.snapshot,&request2.request_id,r2.revision,m.revision,
            CoordinatorControl{actor:actor.clone(),turn:2,request_id:new_id(),native:None,xml:Some(CoordinatorXmlReceipt{logical_id:new_id(),permit_sequence:3,call_sha256:"b".repeat(64)})},true,"Fresh manual epoch review".into(),&guard,&||true)?;
        let request=request2;
        // Existing Retry policy rejects an active downstream consumer. The
        // Consume action must roll back too; approval remains untouched.
        let dependent=f.store.add_task(TaskSpec{prompt_config:None,title:"Dependent".into(),prompt:"Existing work".into(),dependencies:vec![f.source.clone()],parent_id:None})?;
        let d=task(&f.store,&dependent);
        let claimed=f.store.claim_ready(1,&BTreeMap::from([(dependent.clone(),d.revision)]))?.remove(0);
        f.store.mark_running(&dependent,&claimed.run_id)?;
        let blocked=f.store.snapshot()?;
        assert!(f.store.consume_reviewed_task_reclaim(&f.project,&f.snapshot,&approved,&source,&request.manual_session_epoch,&actor,&guard,&||true).is_err());
        assert_eq!(f.store.snapshot()?,blocked);
        assert_eq!(f.store.task_reclaim_history(&f.project,&f.snapshot,&f.source,&guard,&||true)?,vec![old_receipt.clone(),approved.clone()]);
        f.store.finish(&dependent,&claimed.run_id,TaskStatus::Succeeded,"Dependent complete")?;
        let consumed=f.store.consume_reviewed_task_reclaim(&f.project,&f.snapshot,&approved,&source,&request.manual_session_epoch,&actor,&guard,&||true)?;
        let pending=task(&f.store,&f.source);
        assert_eq!(pending.status,TaskStatus::Pending);assert!(pending.active_run.is_none());
        assert!(matches!(consumed.state,ReclaimState::Consumed{approval_revision,pending_revision,..} if approval_revision==approved.revision&&pending_revision==pending.revision));
        let stable=f.store.snapshot()?;
        assert!(f.store.consume_reviewed_task_reclaim(&f.project,&f.snapshot,&approved,&source,&request.manual_session_epoch,&actor,&guard,&||true).is_err());
        assert_eq!(f.store.snapshot()?,stable);
        let live=f.store.coordinator_progress()?.unwrap();
        f.store.append(vec![Action::Coordinator{operation:CoordinatorEvent::Close{expected:live.revision}}])?;
        let control=f.project.root().join("schedule");let Fixture{_temp,project,snapshot,store,source,target:_,run:_}=f;drop(store);
        let reopened=StudyStore::open(&control)?;
        assert_eq!(reopened.task_reclaim_history(&project,&snapshot,&source,&guard,&||true)?,vec![old_receipt,consumed]);
        assert_eq!(task(&reopened,&source),pending);
        Ok(())
    }
    #[test]
    fn handoff_sqlite_terminal_reclaim_records_exact_coordinator_without_restart()->Result<()>{
        let mut f=fixture()?;let guard=ResultGuard::default();
        f.store.finish(&f.source,&f.run,TaskStatus::Succeeded,"Archived work")?;
        let a=AttemptAgentReceipt{prompt_graph:None, profile_id:"synthetic".into(),profile_revision:1,profile_name:"Synthetic".into(),executable_sha256:"a".repeat(64),prompt_sha256:"b".repeat(64),
            role:Some(AttemptRoleReceipt{project_id:f.snapshot.id.clone(),project_generation:f.snapshot.generation,binding_id:new_id(),binding_revision:1,role:crate::study_project::StudyAgentRole::Coordinator,name:"Coordinator".into()})};
        let chat=new_id();
        f.store.append(vec![Action::Coordinator{operation:CoordinatorEvent::Reserve{project:f.snapshot.id.clone(),conversation:chat.clone(),expected:None,agent:a.clone(),auxiliary_fingerprint:None}}])?;
        let m=f.store.coordinator_progress()?.unwrap();let actor=CoordinatorActor{project_id:f.snapshot.id.clone(),project_generation:f.snapshot.generation,conversation_id:chat.clone(),session_epoch:new_id(),agent:a};
        f.store.append(vec![Action::Coordinator{operation:CoordinatorEvent::Activate{expected:m.revision,actor:actor.clone()}}])?;
        let m=f.store.coordinator_progress()?.unwrap();let old=task(&f.store,&f.source);
        let request=ReclaimRequest{request_id:new_id(),task_id:f.source.clone(),terminal_revision:old.revision,terminal_attempt_id:f.run.clone(),manual_session_epoch:new_id(),
            coordinator:HandoffEndpoint::Coordinator{conversation_id:chat,revision:m.revision,session_epoch:actor.session_epoch.clone()},reason:"Review old research".into()};
        assert!(f.store.request_task_reclaim(&f.project,&f.snapshot,request.clone(),&guard,&||false).is_err());
        let requested=f.store.request_task_reclaim(&f.project,&f.snapshot,request.clone(),&guard,&||true)?;
        assert_eq!(f.store.request_task_reclaim(&f.project,&f.snapshot,request.clone(),&guard,&||true)?,requested);
        let mut other=actor.clone();other.session_epoch=new_id();
        let invalid=CoordinatorControl{actor:other,turn:1,request_id:new_id(),native:None,xml:None};
        assert!(f.store.decide_task_reclaim(&f.project,&f.snapshot,&request.request_id,requested.revision,m.revision,invalid,true,"Allow".into(),&guard,&||true).is_err());
        let missing=CoordinatorControl{actor:actor.clone(),turn:1,request_id:new_id(),native:None,xml:None};
        assert!(f.store.decide_task_reclaim(&f.project,&f.snapshot,&request.request_id,requested.revision,m.revision,missing.clone(),true,"Unproved".into(),&guard,&||true).is_err());
        // Existing hash-chained legacy decision without a transport receipt
        // remains readable on replay, but cannot be written anew.
        let legacy=ReclaimEvent::Decide{expected:requested.revision,coordinator_revision:m.revision,control:missing,approved:true,reason:"Legacy decision".into()};
        let mut old_projection=f.store.state.clone();
        old_projection.apply_reclaim(requested.revision+1,&request.request_id,&legacy,false)?;
        assert!(matches!(old_projection.handoffs.reclaims[&request.request_id].state,ReclaimState::Approved{..}));
        let accepted=CoordinatorControl{actor:actor.clone(),turn:1,request_id:new_id(),native:None,xml:Some(CoordinatorXmlReceipt{logical_id:new_id(),permit_sequence:1,call_sha256:"a".repeat(64)})};
        let mut mixed=accepted.clone();mixed.native=Some(CoordinatorNativeReceipt{logical_id:new_id(),permit_sequence:2,call_sha256:"b".repeat(64)});
        assert!(f.store.decide_task_reclaim(&f.project,&f.snapshot,&request.request_id,requested.revision,m.revision,mixed,true,"Mixed proof".into(),&guard,&||true).is_err());
        let approved=f.store.decide_task_reclaim(&f.project,&f.snapshot,&request.request_id,requested.revision,m.revision,accepted.clone(),true,"Allow new review".into(),&guard,&||true)?;
        assert!(matches!(approved.state,ReclaimState::Approved{..}));assert_eq!(task(&f.store,&f.source),old);
        assert!(f.store.decide_task_reclaim(&f.project,&f.snapshot,&request.request_id,approved.revision,m.revision,accepted,false,"Replay".into(),&guard,&||true).is_err());
        // New coordinator epoch can receive a new request without erasing
        // the stale approval; same epoch duplicate remains denied.
        let mut again=request.clone();again.request_id=new_id();
        assert!(f.store.request_task_reclaim(&f.project,&f.snapshot,again.clone(),&guard,&||true).is_err());
        let live=f.store.coordinator_progress()?.unwrap();
        f.store.append(vec![Action::Coordinator{operation:CoordinatorEvent::Close{expected:live.revision}}])?;
        let closed=f.store.coordinator_progress()?.unwrap();
        f.store.append(vec![Action::Coordinator{operation:CoordinatorEvent::Reserve{project:f.snapshot.id.clone(),conversation:actor.conversation_id.clone(),expected:Some(closed.revision),agent:actor.agent.clone(),auxiliary_fingerprint:None}}])?;
        let reserved=f.store.coordinator_progress()?.unwrap();let next=CoordinatorActor{session_epoch:new_id(),..actor};
        f.store.append(vec![Action::Coordinator{operation:CoordinatorEvent::Activate{expected:reserved.revision,actor:next.clone()}}])?;
        let live=f.store.coordinator_progress()?.unwrap();
        again.coordinator=HandoffEndpoint::Coordinator{conversation_id:next.conversation_id.clone(),revision:live.revision,session_epoch:next.session_epoch.clone()};
        let source=crate::agent_chat_catalog::ManualTaskSource{project_id:f.snapshot.id.clone(),project_generation:f.snapshot.generation,task_id:f.source.clone(),task_revision:old.revision,status:old.status,
            attempt_id:Some(f.run.clone()),attempt_claim_revision:Some(old.revision-2),source_epoch:None};
        let unchanged=f.store.snapshot()?;
        assert!(f.store.consume_reviewed_task_reclaim(&f.project,&f.snapshot,&approved,&source,&request.manual_session_epoch,&next,&guard,&||true).is_err());
        assert_eq!(f.store.snapshot()?,unchanged);
        let requested_again=f.store.request_task_reclaim(&f.project,&f.snapshot,again,&guard,&||true)?;
        assert_eq!(requested_again.state,ReclaimState::Requested);
        let history=f.store.reclaim_history_page(&f.project,&f.snapshot,&next.conversation_id,0,1,&guard,&||true)?;
        assert_eq!(history.records,vec![approved.clone()]);
        assert_eq!(f.store.reclaim_history_page(&f.project,&f.snapshot,&next.conversation_id,history.next_after.unwrap(),1,&guard,&||true)?.records,vec![requested_again.clone()]);
        let control=f.project.root().join("schedule");let Fixture{_temp,project,snapshot,store,source,target:_,run:_}=f;drop(store);
        let reopened=StudyStore::open(&control)?;
        assert_eq!(reopened.task_reclaim_history(&project,&snapshot,&source,&guard,&||true)?,vec![approved,requested_again]);assert_eq!(task(&reopened,&source),old);Ok(())
    }
    #[test]
    fn handoff_sqlite_reference_verification_and_guarded_provenance()->Result<()>{
        let mut f=fixture()?;let guard=ResultGuard::default();
        let literature=LiteratureSnapshot{unit_id:new_id(),revision:1,title:"Synthetic evidence".into(),doi:Some("https://doi.org/10.1234/Example".into()),url:None,creators:vec!["Synthetic".into()],date:Some("2026".into()),publication:None,item_type:None,result_seal_sha256:None};
        f.snapshot=f.project.link(f.snapshot.generation,literature)?;
        let reference=&f.snapshot.references[0];let r=reference.current().unwrap();
        let mut s=submission(&f);s.kind=HandoffKind::Verification;
        s.references.push(HandoffReference{reference_id:reference.id.clone(),reference_generation:r.generation,unit_id:r.literature.unit_id.clone(),unit_revision:r.literature.revision,status:r.status,doi:Some("10.1234/example".into()),locator:Some(EvidenceLocator::PdfPage{page:3})});
        s.verification=Some(VerificationFinding{category:VerificationCategory::CitationSupport,outcome:VerificationFindingOutcome::NotSupported,summary:"原文不能支撑论断".into(),reference_ids:vec![reference.id.clone()],artifact_paths:vec![]});
        let mut invalid=s.clone();invalid.references[0].locator=None;
        assert!(f.store.enqueue_handoff(&f.project,&f.snapshot,invalid,&guard,&||true).is_err());
        let mut invalid=s.clone();invalid.references[0].doi=Some("10.1234/wrong".into());
        assert!(f.store.enqueue_handoff(&f.project,&f.snapshot,invalid,&guard,&||true).is_err());
        let mut invalid=s.clone();invalid.artifacts[0].relative_path="../external".into();
        assert!(f.store.enqueue_handoff(&f.project,&f.snapshot,invalid,&guard,&||true).is_err());
        let mut invalid=s.clone();invalid.target=invalid.source.clone();
        assert!(f.store.enqueue_handoff(&f.project,&f.snapshot,invalid,&guard,&||true).is_err());
        let mut invalid=s.clone();invalid.source=HandoffEndpoint::Task{task_id:f.source.clone(),revision:task(&f.store,&f.source).revision,attempt_id:Some(new_id())};
        assert!(f.store.enqueue_handoff(&f.project,&f.snapshot,invalid,&guard,&||true).is_err());
        let mut invalid=s.clone();invalid.summary="研".repeat(129);
        assert!(f.store.enqueue_handoff(&f.project,&f.snapshot,invalid,&guard,&||true).is_err());
        // The normal ResultGuard preserves deliberately low-information
        // placeholders; use a varied synthetic credential-shaped token and a
        // separately registered synthetic matcher sentinel, never a real key.
        let mut invalid=s.clone();invalid.summary=format!("sk-{}","SyntheticCode0123456789Fixture");
        assert!(f.store.enqueue_handoff(&f.project,&f.snapshot,invalid,&guard,&||true).is_err());
        let sentinel=b"synthetic-handoff-guard-314159";
        guard.replace_matcher(std::sync::Arc::new(move|bytes|bytes.windows(sentinel.len()).any(|w|w==sentinel)));
        let mut invalid=s.clone();invalid.summary=String::from_utf8(sentinel.to_vec())?;
        assert!(f.store.enqueue_handoff(&f.project,&f.snapshot,invalid,&guard,&||true).is_err());
        assert!(f.store.enqueue_handoff(&f.project,&f.snapshot,s.clone(),&guard,&||false).is_err());
        assert!(page(&f,&guard)?.records.is_empty());
        let receipt=f.store.enqueue_handoff(&f.project,&f.snapshot,s.clone(),&guard,&||true)?;
        assert_eq!(page(&f,&guard)?.records[0].submission,s);
        guard.block();assert!(page(&f,&guard).is_err());assert!(f.store.offer_handoff(&f.project,&f.snapshot,&receipt.id,receipt.sequence,&guard,&||true).is_err());
        Ok(())
    }
}
