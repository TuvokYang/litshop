//! Typed graph signal handoff remains one scheduler journal event per target.
//! Only an accepted tool origin and opaque registered route may publish it.
use super::*;
use crate::prompt_framework::{AuthorizedSignalRoute,SignalRouteReceipt};
use litshop_plugins::{acp::{NativeInvocation,OwnedTurnGuard},agent_loop::LoopPermit,research_xml::XmlToolCall};

const MAX_SIGNAL_FANOUT:usize=8;
fn hash_data<T:Serialize>(v:&T)->Result<String>{Ok(format!("{:x}",Sha256::digest(serde_json::to_vec(v)?)))}
#[derive(Clone,Debug,Eq,PartialEq,Serialize,Deserialize)]
#[serde(rename_all="snake_case")]
pub enum SignalProtocol{Native,Xml}
#[derive(Clone,Debug,Eq,PartialEq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SignalOriginReceipt{
    pub protocol:SignalProtocol,pub session_epoch:String,pub logical_id:String,pub turn:u64,pub permit_sequence:u64,
    pub call_sha256:String,pub batch_sha256:String,
}
#[derive(Clone,Debug,Eq,PartialEq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RoutedHandoffReceipt{pub route:SignalRouteReceipt,pub origin:SignalOriginReceipt}
#[derive(Clone,Debug,PartialEq,Eq,Ord,PartialOrd)]
pub(super) struct SignalOriginKey(String,String,u64,u64);
#[derive(Clone,Default)]
pub(super) struct RecordedSignalBatch{batch_sha256:String,events:BTreeSet<String>,targets:BTreeSet<(String,String)>}
impl SignalOriginReceipt{
    fn key(&self)->SignalOriginKey{SignalOriginKey(self.session_epoch.clone(),self.logical_id.clone(),self.turn,self.permit_sequence)}
    fn validate(&self)->Result<()>{
        ensure!(handoff_id(&self.session_epoch)&&handoff_id(&self.logical_id)&&self.turn>0&&self.permit_sequence>0
            &&digest(&self.call_sha256)&&digest(&self.batch_sha256),"Invalid actual signal invocation receipt");Ok(())
    }
}
/// Nonserializable accepted-call identity + still-live turn guard; neither
/// model arguments nor a recorded session status can construct this proof.
pub struct VerifiedSignalOrigin{
    protocol:SignalProtocol,session_epoch:String,logical_id:String,turn:u64,permit_sequence:u64,
    call_sha256:String,guard:OwnedTurnGuard,
}
impl VerifiedSignalOrigin{
    pub(crate) fn native(invocation:&NativeInvocation,args:&Value,guard:OwnedTurnGuard)->Result<Self>{
        ensure!(guard(),"Signal invocation revoked");
        Ok(Self{protocol:SignalProtocol::Native,session_epoch:invocation.session_epoch().into(),logical_id:invocation.logical_id().into(),
            turn:invocation.turn(),permit_sequence:invocation.permit_sequence(),call_sha256:hash_data(&(invocation.call_id(),args))?,guard})
    }
    pub(crate) fn xml(permit:&LoopPermit,call:&XmlToolCall,guard:OwnedTurnGuard)->Result<Self>{
        ensure!(permit.guard_current()&&guard(),"Signal effect permit revoked");
        let token=permit.token();let proof=permit.clone();
        let guard:OwnedTurnGuard=std::sync::Arc::new(move||proof.guard_current()&&guard());
        Ok(Self{protocol:SignalProtocol::Xml,session_epoch:token.key().session_epoch.clone(),logical_id:token.key().logical_id.clone(),
            turn:token.turn(),permit_sequence:token.sequence(),call_sha256:hash_data(&(call.id.as_str(),&call.arguments))?,guard})
    }
    pub fn session_epoch(&self)->&str{&self.session_epoch}
    pub fn turn(&self)->u64{self.turn}
    pub fn protocol(&self)->&SignalProtocol{&self.protocol}
    pub(crate) fn current(&self)->bool{(self.guard)()}
    pub(crate) fn guard_copy(&self)->OwnedTurnGuard{self.guard.clone()}
    fn receipt(&self,batch_sha256:String)->Result<SignalOriginReceipt>{
        let r=SignalOriginReceipt{protocol:self.protocol.clone(),session_epoch:self.session_epoch.clone(),logical_id:self.logical_id.clone(),
            turn:self.turn,permit_sequence:self.permit_sequence,call_sha256:self.call_sha256.clone(),batch_sha256};r.validate()?;Ok(r)
    }
}
pub(super) fn handoff_payload_digest(submission:&HandoffSubmission,route:Option<&RoutedHandoffReceipt>)->Result<String>{
    // Preserve existing unrouted v1 journal/API payload fingerprints.
    match route{None=>hash_data(submission),Some(route)=>hash_data(&(submission,route))}
}
impl Projection{
    pub(super) fn validate_routed_signal(&self,project:&str,generation:u64,submission:&HandoffSubmission,proof:&RoutedHandoffReceipt,admitted_target:bool)->Result<()>{
        proof.origin.validate()?;proof.route.validate_submission(project,generation,submission)?;
        let source=self.task(&proof.route.source_task)?;let target=self.task(&proof.route.target_task)?;
        ensure!(source.timeline.last_run.as_deref()==Some(proof.route.source_attempt.as_str()),"Signal source attempt changed");
        proof.route.validate_source_task(&source.task)?;proof.route.validate_target_task(&target.task)?;
        proof.route.validate_source_agent(source.timeline.last_agent.as_ref().context("Signal source was not admitted")?)?;
        ensure!(matches!(&submission.target,HandoffEndpoint::Task{attempt_id:None,..}),"Signal initial handoff needs an exact pending target");
        if admitted_target{
            ensure!(target.task.status==TaskStatus::Running,"Signal target not running");
            proof.route.validate_target_agent(target.timeline.last_agent.as_ref().context("Signal target was not admitted")?)?;
        }else{ensure!(target.task.status==TaskStatus::Pending,"Signal target is no longer pending");}
        Ok(())
    }
    pub(super) fn record_signal_origin(&mut self,id:&str,proof:&RoutedHandoffReceipt)->Result<()>{
        let batch=self.handoffs.signal_origins.entry(proof.origin.key()).or_insert_with(||RecordedSignalBatch{
            batch_sha256:proof.origin.batch_sha256.clone(),events:BTreeSet::new(),targets:BTreeSet::new()});
        ensure!(batch.batch_sha256==proof.origin.batch_sha256&&batch.events.len()<MAX_SIGNAL_FANOUT
            &&batch.events.insert(id.into())&&batch.targets.insert((proof.route.target_task.clone(),proof.route.input_slot.clone())),"Signal invocation replay or duplicate destination");Ok(())
    }
}
impl StudyStore{
    /// Host adapter consumes one accepted source effect and all exact frozen
    /// target route seals. Either every bounded handoff row commits in the
    /// existing scheduler transaction or none do. Does not grant a task.
    pub(crate) fn enqueue_authorized_signal_batch(&mut self,project:&StudyProject,snapshot:&ProjectSnapshot,origin:VerifiedSignalOrigin,
        routes:Vec<(AuthorizedSignalRoute,HandoffSubmission)>,result_guard:&ResultGuard,guard:&dyn Fn()->bool)->Result<Vec<HandoffReceipt>>{
        self.handoff_scope(project,snapshot)?;
        ensure!((1..=MAX_SIGNAL_FANOUT).contains(&routes.len())&&origin.current()&&guard(),"Invalid or revoked signal fanout");
        let entries=routes.into_iter().map(|(seal,payload)|(seal.into_receipt(),payload)).collect::<Vec<_>>();
        let first=&entries[0].0;let mut destinations=BTreeSet::new();
        ensure!(entries.iter().all(|(r,_)|r.project_id==snapshot.id&&r.project_generation==snapshot.generation&&r.graph_revision==first.graph_revision
            &&r.graph_digest==first.graph_digest&&r.source_task==first.source_task&&r.source_attempt==first.source_attempt&&r.output_port==first.output_port&&r.schema==first.schema
            &&destinations.insert((r.target_task.clone(),r.input_slot.clone()))),"Mixed/duplicated signal fanout route");
        let receipt=origin.receipt(hash_data(&entries)?)?;
        ensure!(!self.state.handoffs.signal_origins.contains_key(&receipt.key()),"Signal invocation already committed; no replay");
        let payload=serde_json::to_value(&entries)?;result_guard.check_json(&payload)?;
        ensure!(serde_json::to_vec(&entries)?.len()<=96*1024,"Signal fanout payload exceeds budget");
        let current=||origin.current()&&guard()&&result_guard.check_json(&payload).is_ok();
        project.try_with_reviewed_snapshot(snapshot,||{
            let mut actions=Vec::new();let mut ids=Vec::new();
            for (route,submission) in entries{
                submission.validate()?;submission.validate_references(snapshot)?;
                let id=new_id();ids.push(id.clone());
                let provenance=RoutedHandoffReceipt{route,origin:receipt.clone()};
                actions.push(Action::Handoff{operation:HandoffEvent::Enqueue{id,project_id:snapshot.id.clone(),project_generation:snapshot.generation,submission,route:Some(provenance)}});
            }
            self.append_guarded(actions,&current)?;
            ids.into_iter().map(|id|{let row=self.current_handoff(snapshot,&id)?;Ok(HandoffReceipt{id,sequence:row.sequence,duplicate:false})}).collect()
        })
    }
}
