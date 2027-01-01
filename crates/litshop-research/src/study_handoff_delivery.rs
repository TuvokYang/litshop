//! A host journal port, not a model-facing tool or proof of ACP dispatch.
//! One persistent row has incoming/outgoing views and one API claim.
use super::*;

const MAX_BATCH:usize=8;
const MAX_BATCH_BYTES:usize=64*1024;
const MAX_RECLAIMS:usize=1024;
const RECLAIM_APPROVAL_TTL_MS:u64=5*60*1000;

#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub enum HandoffDirection { Incoming, Outgoing }
#[derive(Clone,Debug,Eq,PartialEq)]
pub struct HandoffHistoryItem { pub direction:HandoffDirection,pub record:HandoffRecord,pub owner_replacement:Option<ReplacementHandoffOrigin> }
#[derive(Clone,Debug,Eq,PartialEq)]
pub struct HandoffHistoryPage { pub records:Vec<HandoffHistoryItem>,pub next_after:Option<u64> }

#[derive(Clone,Debug,Eq,PartialEq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HandoffDeliveryItem {
    pub event_id:String,pub record_revision:u64,pub payload_sha256:String,pub payload:HandoffSubmission,
    #[serde(default,skip_serializing_if="Option::is_none")] pub route:Option<RoutedHandoffReceipt>,
    #[serde(default,skip_serializing_if="Option::is_none")] pub owner_replacement:Option<ReplacementHandoffOrigin>,
}
/// Non-serializable, immutable owner-side preparation of exact pending work.
pub struct ReviewedHandoffBatch {
    project_id:String,generation:u64,task_id:String,pending_revision:u64,
    items:Vec<HandoffDeliveryItem>,digest:String,
}
impl ReviewedHandoffBatch {
    pub fn items(&self)->&[HandoffDeliveryItem]{&self.items}
    pub fn digest(&self)->&str{&self.digest}
    pub fn validate_target_graph(&self,receipt:Option<&crate::prompt_framework::PromptGraphAttemptReceipt>)->Result<()>{
        for item in &self.items{if let Some(route)=&item.route{route.route.validate_target_config(receipt.context("Routed handoff requires exact reviewed target graph")?)?;}}Ok(())
    }
}
/// These fields must come from the active host SessionManager and reviewed
/// attempt, never model arguments. This journal checks scheduler identity;
/// the caller must check actual session epoch and live transport readiness.
#[derive(Clone,Debug,Eq,PartialEq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HandoffApiRecipient {
    pub task_id:String,pub pending_revision:u64,pub task_revision:u64,
    pub attempt_id:String,pub session_epoch:String,
}
#[derive(Clone,Debug,Eq,PartialEq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HandoffApiClaim {
    pub claim_id:String,pub request_id:String,pub event_id:String,pub payload_sha256:String,
    pub batch_sha256:String,pub recipient:HandoffApiRecipient,
}
/// Move-only claim batch; an ACK records actual host send admission, not
/// delivery to or completion by the model. No automatic retry after claim.
pub struct HandoffClaimBatch {
    project_id:String,generation:u64,claims:Vec<(u64,HandoffApiClaim)>,
}
impl HandoffClaimBatch {
    pub fn claims(&self)->impl Iterator<Item=&HandoffApiClaim>{self.claims.iter().map(|(_,c)|c)}
}
#[derive(Clone,Debug,Eq,PartialEq)]
pub(super) struct DeliveryRequest {
    recipient:HandoffApiRecipient,batch_sha256:String,events:BTreeSet<String>,
}
#[derive(Clone,Debug,Eq,PartialEq,Serialize,Deserialize)]
#[serde(tag="step",rename_all="snake_case",deny_unknown_fields)]
pub(in crate::study_scheduler) enum DeliveryEvent{
    Claim{expected:u64,claim:HandoffApiClaim},
    Resolve{expected:u64,claim:HandoffApiClaim,admitted_turn:Option<u64>},
}

#[derive(Clone,Debug,Eq,PartialEq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReclaimRequest {
    pub request_id:String,pub task_id:String,pub terminal_revision:u64,pub terminal_attempt_id:String,
    /// Actual manually opened host session epoch, not a scheduler attempt.
    pub manual_session_epoch:String,pub coordinator:HandoffEndpoint,pub reason:String,
}
#[derive(Clone,Debug,Eq,PartialEq,Serialize,Deserialize)]
#[serde(tag="kind",rename_all="snake_case",deny_unknown_fields)]
pub enum ReclaimState {
    Requested,
    Approved{coordinator_epoch:String,control_id:String,turn:u64,reason:String},
    Rejected{coordinator_epoch:String,control_id:String,turn:u64,reason:String},
    /// The same accepted decision, consumed once to create one pending
    /// revision through the existing Retry action. No new attempt yet.
    Consumed{coordinator_epoch:String,control_id:String,turn:u64,reason:String,
        approval_revision:u64,approved_ms:u64,pending_revision:u64},
}
#[derive(Clone,Debug,Eq,PartialEq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReclaimRecord {
    pub project_id:String,pub generation:u64,pub request:ReclaimRequest,
    pub sequence:u64,pub revision:u64,pub created_ms:u64,pub updated_ms:u64,pub state:ReclaimState,
    /// New explicit request from another actual manual epoch retires this
    /// receipt without changing its original decision or approval revision.
    #[serde(default,skip_serializing_if="Option::is_none")]
    pub superseded_by:Option<String>,
}
#[derive(Clone,Debug,Eq,PartialEq)]
pub struct ReclaimHistoryPage { pub records:Vec<ReclaimRecord>,pub next_after:Option<u64> }
#[derive(Clone,Debug,Eq,PartialEq,Serialize,Deserialize)]
#[serde(tag="step",rename_all="snake_case",deny_unknown_fields)]
pub(in crate::study_scheduler) enum ReclaimEvent{
    Request{project_id:String,generation:u64,request:ReclaimRequest},
    Decide{expected:u64,coordinator_revision:u64,control:CoordinatorControl,approved:bool,reason:String},
    Consume{expected:u64,coordinator_revision:u64,coordinator_epoch:String,
        manual_session_epoch:String,consumed_ms:u64,pending_revision:u64},
}
fn same_coordinator_epoch(a:&HandoffEndpoint,b:&HandoffEndpoint)->bool{
    matches!((a,b),(HandoffEndpoint::Coordinator{conversation_id:x,session_epoch:u,..},HandoffEndpoint::Coordinator{conversation_id:y,session_epoch:v,..}) if x==y&&u==v)
}
fn body_digest<T:Serialize>(value:&T)->Result<String>{
    Ok(format!("{:x}",Sha256::digest(serde_json::to_vec(value)?)))
}
impl Projection{
    fn validate_delivery_recipient(&self,record:&HandoffRecord,c:&HandoffApiRecipient,exact:bool)->Result<()>{
        ensure!(handoff_id(&c.attempt_id)&&handoff_id(&c.session_epoch)&&c.task_revision>0,"Invalid API recipient identity");
        ensure!(matches!(&record.submission.target,HandoffEndpoint::Task{task_id,revision,attempt_id:None} if task_id==&c.task_id&&*revision==c.pending_revision),"API claim target differs from prepared pending task");
        let task=self.task(&c.task_id)?;
        ensure!(task.claim_from_revision==Some(c.pending_revision)&&task.timeline.last_run.as_deref()==Some(c.attempt_id.as_str())
            &&task.task.status==TaskStatus::Running&&task.task.active_run.as_deref()==Some(c.attempt_id.as_str())
            &&if exact{task.task.revision==c.task_revision}else{task.task.revision>=c.task_revision},"API recipient is not that running attempt");
        if let Some(role)=task.timeline.last_agent.as_ref().and_then(|a|a.role.as_ref()){
            ensure!(role.project_id==record.project_id&&role.project_generation==record.project_generation,"API recipient research lineage differs");
        }
        Ok(())
    }
    pub(super) fn apply_delivery(&mut self,seq:u64,id:&str,event:&DeliveryEvent)->Result<()>{
        match event{
            DeliveryEvent::Claim{expected,claim}=>{
                let record=self.handoffs.records.get(id).context("Handoff missing")?;
                ensure!(record.revision==*expected&&matches!(record.state,HandoffState::Queued|HandoffState::RetryPending)&&record.attempts<MAX_HANDOFF_ATTEMPTS
                    &&claim.event_id==id&&handoff_id(&claim.claim_id)&&handoff_id(&claim.request_id)&&digest(&claim.batch_sha256)
                    &&claim.payload_sha256==signal::handoff_payload_digest(&record.submission,record.route.as_ref())?&&!self.handoffs.offers.contains(&claim.claim_id),"Invalid/replayed API delivery claim");
                self.validate_handoff_source_for_delivery(record)?;
                self.validate_delivery_recipient(record,&claim.recipient,true)?;
                if let Some(route)=&record.route{self.validate_routed_signal(&record.project_id,record.project_generation,&record.submission,route,true)?;}
                let batch=self.handoffs.delivery_requests.entry(claim.request_id.clone()).or_insert_with(||DeliveryRequest{
                    recipient:claim.recipient.clone(),batch_sha256:claim.batch_sha256.clone(),events:BTreeSet::new()});
                ensure!(batch.recipient==claim.recipient&&batch.batch_sha256==claim.batch_sha256&&batch.events.len()<MAX_BATCH&&batch.events.insert(id.into()),"API request ID reused");
                self.handoffs.offers.insert(claim.claim_id.clone());
                let r=self.handoffs.records.get_mut(id).unwrap();r.attempts+=1;r.revision=seq;r.state=HandoffState::ApiClaimed{claim:claim.clone()};
            }
            DeliveryEvent::Resolve{expected,claim,admitted_turn}=>{
                let record=self.handoffs.records.get(id).context("Handoff missing")?;
                ensure!(record.revision==*expected&&matches!(&record.state,HandoffState::ApiClaimed{claim:active} if active==claim)
                    &&admitted_turn.is_none_or(|t|t>0),"Stale/replayed API delivery receipt");
                if admitted_turn.is_some(){self.validate_delivery_recipient(record,&claim.recipient,false)?;}
                let r=self.handoffs.records.get_mut(id).unwrap();r.revision=seq;
                r.state=match admitted_turn{Some(turn)=>HandoffState::ApiAdmitted{claim:claim.clone(),turn:*turn},None=>HandoffState::ApiUncertain{claim:claim.clone()}};
            }
        }Ok(())
    }
    fn validate_reclaim_task(&self,r:&ReclaimRequest,current:bool)->Result<()>{
        ensure!(!self.resident_task(&r.task_id,current),"Dedicated resident requires explicit same-task scope renewal, not manual reclaim");
        let t=self.task(&r.task_id)?;
        ensure!(t.task.revision==r.terminal_revision&&t.timeline.last_run.as_deref()==Some(r.terminal_attempt_id.as_str())
            &&(t.task.status.retryable()||t.task.status==TaskStatus::Succeeded)&&t.task.active_run.is_none(),"Reclaim task no longer has that terminal attempt");
        Ok(())
    }
    pub(super) fn apply_reclaim(&mut self,seq:u64,id:&str,event:&ReclaimEvent,current:bool)->Result<()>{
        match event{
            ReclaimEvent::Request{project_id,generation,request}=>{
                ensure!(id==request.request_id&&handoff_id(id)&&handoff_id(project_id)&&*generation>0
                    &&handoff_id(&request.manual_session_epoch)&&handoff_id(&request.terminal_attempt_id)
                    &&request.manual_session_epoch!=request.terminal_attempt_id&&text_128(&request.reason)
                    &&self.handoffs.project_id.as_ref().is_none_or(|x|x==project_id)&&self.handoffs.reclaims.len()<MAX_RECLAIMS&&!self.handoffs.reclaims.contains_key(id)
                    &&matches!(request.coordinator,HandoffEndpoint::Coordinator{..}),"Invalid/replayed task reclaim request");
                self.validate_reclaim_task(request,current)?;
                self.validate_handoff_endpoint(&request.coordinator,project_id,*generation,false,true)?;
                ensure!(!self.handoffs.reclaims.values().any(|r|r.project_id==*project_id&&r.generation==*generation&&r.request.task_id==request.task_id
                    &&r.request.terminal_revision==request.terminal_revision&&same_coordinator_epoch(&r.request.coordinator,&request.coordinator)
                    &&r.request.manual_session_epoch==request.manual_session_epoch&&r.superseded_by.is_none()
                    &&matches!(r.state,ReclaimState::Requested|ReclaimState::Approved{..})),"Task reclaim already requested or approved for this manual/Coordinator epoch");
                // Same terminal source and Coordinator, but a genuinely new
                // manual epoch (verified by the native owner port): do not
                // let the previous aborted/expired request permanently lock
                // this task. Old decision evidence stays immutable, while
                // the new Request event makes the prior receipt unusable.
                for r in self.handoffs.reclaims.values_mut().filter(|r|r.project_id==*project_id&&r.generation==*generation
                    &&r.request.task_id==request.task_id&&r.request.terminal_revision==request.terminal_revision
                    &&same_coordinator_epoch(&r.request.coordinator,&request.coordinator)&&r.superseded_by.is_none()
                    &&matches!(r.state,ReclaimState::Requested|ReclaimState::Approved{..})){
                    r.superseded_by=Some(id.into());
                }
                self.handoffs.project_id=Some(project_id.clone());
                self.handoffs.reclaims.insert(id.into(),ReclaimRecord{project_id:project_id.clone(),generation:*generation,request:request.clone(),
                    sequence:seq,revision:seq,created_ms:0,updated_ms:0,state:ReclaimState::Requested,superseded_by:None});
            }
            ReclaimEvent::Decide{expected,coordinator_revision,control,approved,reason}=>{
                // Replay preserves historical pre-receipt decision rows.
                // A new decision must prove an actual native XOR XML call.
                ensure!(!current||control.has_transport_receipt(),"Accepted Coordinator transport receipt required");
                let record=self.handoffs.reclaims.get(id).context("Task reclaim request missing")?;
                ensure!(record.revision==*expected&&record.state==ReclaimState::Requested&&record.superseded_by.is_none()&&text_128(reason)
                    &&control.actor.project_id==record.project_id&&control.actor.project_generation==record.generation
                    &&matches!(&record.request.coordinator,HandoffEndpoint::Coordinator{conversation_id,session_epoch,..}
                    if conversation_id==&control.actor.conversation_id&&session_epoch==&control.actor.session_epoch),"Stale/replayed or foreign reclaim decision");
                self.validate_reclaim_task(&record.request,current)?;
                self.coordinator.control(*coordinator_revision,control)?;
                let r=self.handoffs.reclaims.get_mut(id).unwrap();r.revision=seq;
                let (coordinator_epoch,control_id,turn,reason)=(control.actor.session_epoch.clone(),control.request_id.clone(),control.turn,reason.clone());
                r.state=if *approved{ReclaimState::Approved{coordinator_epoch,control_id,turn,reason}}else{ReclaimState::Rejected{coordinator_epoch,control_id,turn,reason}};
                // Deliberately no Retry or Claim: existing owner launch and
                // explicit new attempt admission remain mandatory.
            }
            ReclaimEvent::Consume{expected,coordinator_revision,coordinator_epoch,manual_session_epoch,consumed_ms,pending_revision}=>{
                let record=self.handoffs.reclaims.get(id).context("Reclaim missing")?;
                let ReclaimState::Approved{coordinator_epoch:approved_epoch,control_id,turn,reason}=&record.state else{
                    anyhow::bail!("Reclaim not approved or already consumed")
                };
                ensure!(record.revision==*expected&&record.superseded_by.is_none()&&approved_epoch==coordinator_epoch
                    &&record.request.manual_session_epoch==*manual_session_epoch
                    &&*pending_revision==seq.checked_add(1).context("Reclaim revision overflow")?
                    &&record.updated_ms>0&&*consumed_ms>=record.updated_ms
                    &&consumed_ms.saturating_sub(record.updated_ms)<=RECLAIM_APPROVAL_TTL_MS,
                    "Stale, expired or mismatched reclaim receipt");
                self.validate_reclaim_task(&record.request,current)?;
                let HandoffEndpoint::Coordinator{conversation_id,..}=&record.request.coordinator else{anyhow::bail!("Reclaim coordinator missing")};
                let endpoint=HandoffEndpoint::Coordinator{conversation_id:conversation_id.clone(),revision:*coordinator_revision,
                    session_epoch:coordinator_epoch.clone()};
                self.validate_handoff_endpoint(&endpoint,&record.project_id,record.generation,false,true)?;
                let consumed=ReclaimState::Consumed{coordinator_epoch:coordinator_epoch.clone(),control_id:control_id.clone(),turn:*turn,
                    reason:reason.clone(),approval_revision:*expected,approved_ms:record.updated_ms,pending_revision:*pending_revision};
                let r=self.handoffs.reclaims.get_mut(id).unwrap();r.revision=seq;r.state=consumed;
            }
        }Ok(())
    }
    pub(super) fn observe_reclaim(&mut self,id:&str,event:&ReclaimEvent,time:u64){
        if let Some(r)=self.handoffs.reclaims.get_mut(id){if matches!(event,ReclaimEvent::Request{..}){r.created_ms=time;}r.updated_ms=time;}
    }
}
impl StudyStore{
    /// Same journal rows, not duplicated into separate message stores.
    pub fn handoff_history_page(&self,project:&StudyProject,snapshot:&ProjectSnapshot,participant:&str,after:u64,limit:usize,result_guard:&ResultGuard,guard:&dyn Fn()->bool)->Result<HandoffHistoryPage>{
        self.handoff_scope(project,snapshot)?;ensure!(valid_id(participant)&&(1..=MAX_PAGE).contains(&limit),"Invalid handoff history page");
        project.try_with_reviewed_snapshot(snapshot,||{
            ensure!(guard(),"Handoff history revoked");
            let mut rows=self.state.handoffs.records.values().filter(|r|r.project_id==snapshot.id&&r.sequence>after
                &&(r.submission.target.id()==participant||r.submission.source.id()==participant)).collect::<Vec<_>>();
            rows.sort_by_key(|r|r.sequence);let more=rows.len()>limit;rows.truncate(limit);
            let records=rows.into_iter().map(|r|{result_guard.check_json(&serde_json::to_value(r)?)?;
                Ok(HandoffHistoryItem{direction:if r.submission.source.id()==participant{HandoffDirection::Outgoing}else{HandoffDirection::Incoming},record:r.clone(),owner_replacement:self.state.replacement_handoff_origin(&r.id)})}).collect::<Result<Vec<_>>>()?;
            ensure!(guard(),"Handoff history revoked");
            Ok(HandoffHistoryPage{next_after:if more{records.last().map(|r|r.record.sequence)}else{None},records})
        })
    }
    /// Select all current exact pending records; do not silently truncate an
    /// inbox because an admitted attempt cannot rebind the leftovers.
    pub fn prepare_pending_handoffs(&self,project:&StudyProject,snapshot:&ProjectSnapshot,target:&str,expected:u64,result_guard:&ResultGuard,guard:&dyn Fn()->bool)->Result<Option<ReviewedHandoffBatch>>{
        self.handoff_scope(project,snapshot)?;
        let ids=project.try_with_reviewed_snapshot(snapshot,||{
            ensure!(guard()&&self.state.current(target,expected)?.task.status==TaskStatus::Pending,"Handoff delivery target no longer pending");
            let ids=self.state.handoffs.records.values().filter(|r|r.project_id==snapshot.id&&r.project_generation==snapshot.generation
                &&matches!(&r.submission.target,HandoffEndpoint::Task{task_id,revision,attempt_id:None} if task_id==target&&*revision==expected)
                &&matches!(r.state,HandoffState::Queued|HandoffState::RetryPending)).map(|r|r.id.clone()).collect::<Vec<_>>();
            ensure!(self.state.required_pending_replacement_handoff(target)?.is_none_or(|required|ids.iter().any(|id|id.as_str()==required)),
                "Replacement handoff target/source scope changed; explicit rehandoff or disposition required before launch");
            Ok(ids)
        })?;
        if ids.is_empty(){return Ok(None)}
        self.prepare_handoff_delivery(project,snapshot,target,expected,&ids,result_guard,guard).map(Some)
    }
    /// Freeze exact data before the existing reviewed task prompt is assembled.
    pub fn prepare_handoff_delivery(&self,project:&StudyProject,snapshot:&ProjectSnapshot,target:&str,expected:u64,ids:&[String],result_guard:&ResultGuard,guard:&dyn Fn()->bool)->Result<ReviewedHandoffBatch>{
        self.handoff_scope(project,snapshot)?;
        ensure!((1..=MAX_BATCH).contains(&ids.len())&&unique_strings(ids.iter().map(String::as_str)),"Invalid handoff delivery batch");
        project.try_with_reviewed_snapshot(snapshot,||{
            ensure!(guard()&&self.state.current(target,expected)?.task.status==TaskStatus::Pending,"Handoff delivery target no longer pending");
            let mut records=Vec::new();
            for id in ids{
                let r=self.current_handoff(snapshot,id)?;
                ensure!(matches!(&r.submission.target,HandoffEndpoint::Task{task_id,revision,attempt_id:None} if task_id==target&&*revision==expected)
                    &&matches!(r.state,HandoffState::Queued|HandoffState::RetryPending)&&r.attempts<MAX_HANDOFF_ATTEMPTS,"Handoff target unavailable");
                self.state.validate_handoff_source_for_delivery(r)?;
                r.submission.validate_references(snapshot)?;if let Some(route)=&r.route{self.state.validate_routed_signal(&r.project_id,r.project_generation,&r.submission,route,false)?;}
                result_guard.check_json(&serde_json::to_value(r)?)?;records.push(r);
            }
            records.sort_by_key(|r|r.sequence);
            let items=records.into_iter().map(|r|Ok(HandoffDeliveryItem{event_id:r.id.clone(),record_revision:r.revision,payload_sha256:signal::handoff_payload_digest(&r.submission,r.route.as_ref())?,payload:r.submission.clone(),route:r.route.clone(),owner_replacement:self.state.replacement_handoff_origin(&r.id)})).collect::<Result<Vec<_>>>()?;
            ensure!(serde_json::to_vec(&items)?.len()<=MAX_BATCH_BYTES&&guard(),"Handoff delivery preparation revoked or oversized");
            let digest=body_digest(&items)?;
            Ok(ReviewedHandoffBatch{project_id:snapshot.id.clone(),generation:snapshot.generation,task_id:target.into(),pending_revision:expected,items,digest})
        })
    }
    /// Host-only. The existing dispatch owner must verify exact current
    /// SessionManager epoch, transcript scope and idle Ready state in guard.
    /// A durable claim is consumed even if the process crashes before send.
    pub fn claim_reviewed_handoff_delivery(&mut self,project:&StudyProject,snapshot:&ProjectSnapshot,batch:ReviewedHandoffBatch,recipient:HandoffApiRecipient,request_id:String,result_guard:&ResultGuard,guard:&dyn Fn()->bool)->Result<HandoffClaimBatch>{
        self.handoff_scope(project,snapshot)?;
        ensure!(batch.project_id==snapshot.id&&batch.generation==snapshot.generation&&batch.task_id==recipient.task_id
            &&batch.pending_revision==recipient.pending_revision&&handoff_id(&request_id)&&!self.state.handoffs.delivery_requests.contains_key(&request_id),"Stale or reused reviewed delivery request");
        let payload=serde_json::to_value(&batch.items)?;result_guard.check_json(&payload)?;
        let current=||guard()&&result_guard.check_json(&payload).is_ok();
        project.try_with_reviewed_snapshot(snapshot,||{
            let mut actions=Vec::new();let mut claims=Vec::new();
            for item in &batch.items{
                let r=self.current_handoff(snapshot,&item.event_id)?;r.submission.validate_references(snapshot)?;
                ensure!(r.submission==item.payload&&r.route==item.route&&r.revision==item.record_revision
                    &&self.state.replacement_handoff_origin(&r.id)==item.owner_replacement,"Frozen handoff payload changed");
                let c=HandoffApiClaim{claim_id:new_id(),request_id:request_id.clone(),event_id:item.event_id.clone(),payload_sha256:item.payload_sha256.clone(),
                    batch_sha256:batch.digest.clone(),recipient:recipient.clone()};
                actions.push(Action::Handoff{operation:HandoffEvent::Delivery{id:item.event_id.clone(),step:DeliveryEvent::Claim{expected:item.record_revision,claim:c.clone()}}});claims.push(c);
            }
            self.append_guarded(actions,&current)?;
            let claims=claims.into_iter().map(|c|Ok((self.current_handoff(snapshot,&c.event_id)?.revision,c))).collect::<Result<Vec<_>>>()?;
            Ok(HandoffClaimBatch{project_id:snapshot.id.clone(),generation:snapshot.generation,claims})
        })
    }
    /// Once-only actual send-admission receipt, or mark uncertainty. Caller
    /// must supply actual observed host turn, never a fabricated API success.
    pub fn resolve_handoff_delivery(&mut self,project:&StudyProject,snapshot:&ProjectSnapshot,batch:HandoffClaimBatch,admitted_turn:Option<u64>,guard:&dyn Fn()->bool)->Result<()>{
        self.handoff_scope(project,snapshot)?;
        ensure!(batch.project_id==snapshot.id&&batch.generation==snapshot.generation,"Delivery project generation changed");
        project.try_with_reviewed_snapshot(snapshot,||self.append_guarded(batch.claims.into_iter().map(|(expected,claim)|
            Action::Handoff{operation:HandoffEvent::Delivery{id:claim.event_id.clone(),step:DeliveryEvent::Resolve{expected,claim,admitted_turn}}}).collect(),guard))
    }
    /// Owner/runtime adapter must independently verify the current manually
    /// opened session's exact conversation/epoch. A request is not a grant.
    pub(crate) fn request_task_reclaim(&mut self,project:&StudyProject,snapshot:&ProjectSnapshot,request:ReclaimRequest,result_guard:&ResultGuard,guard:&dyn Fn()->bool)->Result<ReclaimRecord>{
        self.handoff_scope(project,snapshot)?;ensure!(!self.is_resident_task(&request.task_id)?,"Dedicated resident cannot be reclaimed as one-shot");let payload=serde_json::to_value(&request)?;result_guard.check_json(&payload)?;
        let current=||guard()&&result_guard.check_json(&payload).is_ok();
        project.try_with_reviewed_snapshot(snapshot,||{
            ensure!(current(),"Reclaim review revoked");
            if let Some(r)=self.state.handoffs.reclaims.get(&request.request_id){
                ensure!(r.project_id==snapshot.id&&r.generation==snapshot.generation&&r.request==request,"Reclaim ID reused");return Ok(r.clone());
            }
            let id=request.request_id.clone();self.append_guarded(vec![Action::Handoff{operation:HandoffEvent::Reclaim{id:id.clone(),step:ReclaimEvent::Request{project_id:snapshot.id.clone(),generation:snapshot.generation,request}}}],&current)?;
            Ok(self.state.handoffs.reclaims[&id].clone())
        })
    }
    /// Existing accepted CoordinatorControl only; no permission is conferred.
    pub(crate) fn decide_task_reclaim(&mut self,project:&StudyProject,snapshot:&ProjectSnapshot,id:&str,expected:u64,coordinator_revision:u64,control:CoordinatorControl,approved:bool,reason:String,result_guard:&ResultGuard,guard:&dyn Fn()->bool)->Result<ReclaimRecord>{
        let payload=serde_json::json!({"reason":reason});
        // This stage is read-only. Missing/mixed origin, stale request,
        // invalid reason or revoked scope is a definite pre-effect denial,
        // not a reason to stop a valid XML logical attempt. Errors during
        // the following journal append remain potentially uncertain.
        (||->Result<()>{
            ensure!(control.has_transport_receipt()&&text_128(&reason)&&guard(),"Exact live reclaim effect required");
            self.reclaim_for_actor(project,snapshot,id,expected,&control.actor)?;
            ensure!(self.coordinator_progress()?.is_some_and(|m|m.revision==coordinator_revision),"Coordinator revision changed");
            result_guard.check_json(&payload)?;Ok(())
        })().map_err(|_|litshop_plugins::acp::native_research_denied())?;
        let current=||guard()&&result_guard.check_json(&payload).is_ok();
        project.try_with_reviewed_snapshot(snapshot,||{
            let r=self.state.handoffs.reclaims.get(id).context("Reclaim missing")?;
            ensure!(r.project_id==snapshot.id&&r.generation==snapshot.generation,"Reclaim project generation changed");
            self.append_guarded(vec![Action::Handoff{operation:HandoffEvent::Reclaim{id:id.into(),step:ReclaimEvent::Decide{expected,coordinator_revision,control,approved,reason}}}],&current)?;
            Ok(self.state.handoffs.reclaims[id].clone())
        })
    }
    /// The model receives only current, pending requests for its actual
    /// Coordinator actor. No manual message body, epoch, credentials or paths.
    pub(crate) fn pending_reclaims_for_actor(&self,project:&StudyProject,snapshot:&ProjectSnapshot,actor:&CoordinatorActor,
        after:u64,limit:usize,result_guard:&ResultGuard,guard:&dyn Fn()->bool)->Result<(Vec<Value>,Option<u64>)>{
        self.handoff_scope(project,snapshot)?;
        ensure!((1..=16).contains(&limit),"Invalid reclaim page");
        project.try_with_reviewed_snapshot(snapshot,||{
            let main=self.coordinator_progress()?.context("Coordinator unavailable")?;
            ensure!(guard()&&main.phase==CoordinatorPhase::RecordedActive&&main.actor.as_ref()==Some(actor),"Coordinator scope changed");
            let mut records=vec![];
            let mut rows=self.state.handoffs.reclaims.values().filter(|r|r.project_id==snapshot.id&&r.generation==snapshot.generation&&r.sequence>after
                &&r.state==ReclaimState::Requested&&r.superseded_by.is_none()&&matches!(&r.request.coordinator,HandoffEndpoint::Coordinator{conversation_id,session_epoch,..} if conversation_id==&actor.conversation_id&&session_epoch==&actor.session_epoch)
                &&self.state.validate_reclaim_task(&r.request,true).is_ok()).collect::<Vec<_>>();
            rows.sort_by_key(|r|r.sequence);let more=rows.len()>limit;rows.truncate(limit);
            for r in &rows{
                let task=&self.state.task(&r.request.task_id)?.task;
                records.push(serde_json::json!({"request_id":r.request.request_id,"request_revision":r.revision,
                    "task_id":r.request.task_id,"task_revision":r.request.terminal_revision,"task_title":task.title,
                    "task_status":task.status,"reason":r.request.reason}));
            }
            result_guard.check_json(&serde_json::to_value(&records)?)?;ensure!(guard(),"Coordinator read revoked");
            Ok((records,more.then(||rows.last().unwrap().sequence)))
        })
    }
    pub(crate) fn reclaim_for_actor(&self,project:&StudyProject,snapshot:&ProjectSnapshot,id:&str,expected:u64,actor:&CoordinatorActor)->Result<ReclaimRecord>{
        self.handoff_scope(project,snapshot)?;
        let m=self.coordinator_progress()?.context("Coordinator missing")?;
        let r=self.state.handoffs.reclaims.get(id).context("Reclaim missing")?;
        ensure!(m.phase==CoordinatorPhase::RecordedActive&&m.actor.as_ref()==Some(actor)&&r.revision==expected
            &&r.project_id==snapshot.id&&r.generation==snapshot.generation&&r.state==ReclaimState::Requested&&r.superseded_by.is_none()
            &&matches!(&r.request.coordinator,HandoffEndpoint::Coordinator{conversation_id,session_epoch,..} if conversation_id==&actor.conversation_id&&session_epoch==&actor.session_epoch),"Reclaim no longer pending for this Coordinator");
        self.state.validate_reclaim_task(&r.request,true)?;Ok(r.clone())
    }
    pub(crate) fn exact_reclaim(&self,project:&StudyProject,snapshot:&ProjectSnapshot,request_id:&str)->Result<ReclaimRecord>{
        self.handoff_scope(project,snapshot)?;
        let r=self.state.handoffs.reclaims.get(request_id).context("Reclaim missing")?;
        ensure!(r.project_id==snapshot.id&&r.generation==snapshot.generation,"Reclaim project generation changed");Ok(r.clone())
    }
    /// Crate-private actual manual runtime consumption. The caller's guard
    /// must prove the real manual actor/epoch and actual current Coordinator
    /// worker, not an owner boolean or journal observation alone. Validation
    /// inside the scheduler transaction repeats exact old task and decision.
    /// Consume and Retry are committed together. The resulting Pending task
    /// is not yet granted, claimed or launched; normal reviewed dispatch.
    pub(crate) fn consume_reviewed_task_reclaim(&mut self,project:&StudyProject,snapshot:&ProjectSnapshot,
        reviewed:&ReclaimRecord,source:&crate::agent_chat_catalog::ManualTaskSource,manual_epoch:&str,
        actor:&CoordinatorActor,result_guard:&ResultGuard,guard:&dyn Fn()->bool)->Result<ReclaimRecord>{
        self.handoff_scope(project,snapshot)?;
        let id=&reviewed.request.request_id;let expected=reviewed.revision;
        let r=self.state.handoffs.reclaims.get(id).context("Reclaim missing")?.clone();
        ensure!(&r==reviewed&&r.superseded_by.is_none()&&r.project_id==snapshot.id&&r.generation==snapshot.generation&&r.revision==expected
            &&source.project_id==r.project_id&&source.project_generation==r.generation&&source.task_id==r.request.task_id
            &&source.task_revision==r.request.terminal_revision&&source.attempt_id.as_deref()==Some(r.request.terminal_attempt_id.as_str())
            &&manual_epoch==r.request.manual_session_epoch&&actor.project_id==r.project_id&&actor.project_generation==r.generation,
            "Reclaim source/decision scope changed");
        let m=self.coordinator_progress()?.context("Current Coordinator missing")?;
        ensure!(m.phase==CoordinatorPhase::RecordedActive&&m.actor.as_ref()==Some(actor),"Coordinator approval actor changed");
        let ReclaimState::Approved{coordinator_epoch,reason,..}=&r.state else{anyhow::bail!("Reclaim not approved or consumed")};
        ensure!(coordinator_epoch==&actor.session_epoch,"Coordinator approval belongs to old epoch");
        result_guard.check_bytes(reason.as_bytes())?;
        let now=millis()?;
        let fresh=||millis().is_ok_and(|n|n>=r.updated_ms&&n-r.updated_ms<=RECLAIM_APPROVAL_TTL_MS);
        let current=||guard()&&fresh()&&result_guard.check_bytes(reason.as_bytes()).is_ok();
        let pending_revision=self.head.seq.checked_add(2).context("Reclaim revision overflow")?;
        let step=ReclaimEvent::Consume{expected,coordinator_revision:m.revision,coordinator_epoch:actor.session_epoch.clone(),
            manual_session_epoch:manual_epoch.into(),consumed_ms:now,pending_revision};
        project.try_with_reviewed_snapshot(snapshot,||{
            ensure!(current(),"Reclaim authority revoked or expired");
            self.append_guarded(vec![
                Action::Handoff{operation:HandoffEvent::Reclaim{id:id.into(),step}},
                Action::Retry{id:r.request.task_id.clone(),expected:r.request.terminal_revision,reason:reason.clone(),resident_binding:None},
            ],&current)?;
            let task=self.state.current(&r.request.task_id,pending_revision)?;
            ensure!(task.task.status==TaskStatus::Pending,"Reclaim committed; inspect scheduler");
            Ok(self.state.handoffs.reclaims[id].clone())
        })
    }
    /// Incoming requests for a Coordinator conversation and outgoing
    /// requests for a terminal task are the same journal rows.
    pub fn reclaim_history_page(&self,project:&StudyProject,snapshot:&ProjectSnapshot,participant:&str,after:u64,limit:usize,result_guard:&ResultGuard,guard:&dyn Fn()->bool)->Result<ReclaimHistoryPage>{
        self.handoff_scope(project,snapshot)?;ensure!(valid_id(participant)&&(1..=MAX_PAGE).contains(&limit),"Invalid reclaim history page");
        project.try_with_reviewed_snapshot(snapshot,||{
            ensure!(guard(),"Reclaim history revoked");
            let mut rows=self.state.handoffs.reclaims.values().filter(|r|r.project_id==snapshot.id&&r.sequence>after
                &&(r.request.task_id==participant||r.request.coordinator.id()==participant)).collect::<Vec<_>>();
            rows.sort_by_key(|r|r.sequence);let more=rows.len()>limit;rows.truncate(limit);
            let records=rows.into_iter().map(|r|{result_guard.check_json(&serde_json::to_value(r)?)?;Ok(r.clone())}).collect::<Result<Vec<_>>>()?;
            ensure!(guard(),"Reclaim history revoked");Ok(ReclaimHistoryPage{next_after:if more{records.last().map(|r|r.sequence)}else{None},records})
        })
    }
    pub fn task_reclaim_history(&self,project:&StudyProject,snapshot:&ProjectSnapshot,task_id:&str,result_guard:&ResultGuard,guard:&dyn Fn()->bool)->Result<Vec<ReclaimRecord>>{
        self.handoff_scope(project,snapshot)?;ensure!(valid_id(task_id),"Invalid reclaim task identity");
        project.try_with_reviewed_snapshot(snapshot,||{
            ensure!(guard(),"Reclaim history revoked");
            let mut records=self.state.handoffs.reclaims.values().filter(|r|r.project_id==snapshot.id&&r.request.task_id==task_id).map(|r|{result_guard.check_json(&serde_json::to_value(r)?)?;Ok(r.clone())}).collect::<Result<Vec<_>>>()?;
            records.sort_by_key(|r|r.sequence);ensure!(guard(),"Reclaim history revoked");Ok(records)
        })
    }
}
