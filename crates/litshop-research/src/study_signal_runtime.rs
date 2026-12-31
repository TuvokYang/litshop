//! Sole scheduler owner accepts actual native/XML tool calls through a bounded
//! in-memory rendezvous. It writes only the existing handoff journal; the
//! waiting channel is not a second persisted event queue or a task grant.
use anyhow::{anyhow,ensure,Context,Result};
use serde::Deserialize;
use serde_json::{json,Value};
use std::{sync::{mpsc,Arc,atomic::{AtomicBool,Ordering}},time::{Duration,Instant}};
use crate::{prompt_framework::{FrozenTaskBinding,PromptGraphRegistry,SignalKind,SignalSchema},
    study_project::{StudyProject,StudySnapshot},study_scheduler::{StudyStore,HandoffEndpoint,HandoffKind,HandoffSubmission,HandoffReference,HandoffArtifact,VerificationFinding,VerifiedSignalOrigin}};
use litshop_plugins::{acp::{NativeInvocation,OwnedTurnGuard},agent_loop::LoopPermit,research_xml::XmlToolCall,execution_result_guard::ResultGuard};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SignalData{
    summary:String,
    #[serde(default)]references:Vec<HandoffReference>,
    #[serde(default)]artifacts:Vec<HandoffArtifact>,
    #[serde(default)]remaining_todo_ids:Vec<String>,
    #[serde(default)]verification:Option<VerificationFinding>,
}
pub(crate) fn definition(binding:Option<&FrozenTaskBinding>)->Option<Value>{
    let b=binding.filter(|b|b.durable_receipt().is_some())?;
    let ports=b.contract().outputs.iter().filter(|p|p.schema==SignalSchema::handoff(p.schema.kind)
        &&b.links().iter().any(|l|l.source_task==b.contract().task_id&&l.output_port==p.id))
        .map(|p|p.id.clone()).collect::<Vec<_>>();
    (!ports.is_empty()).then(||litshop_plugins::signal_wire::definition(&ports))
}
pub(crate) struct PendingSignal{
    pub run:String,pub origin:VerifiedSignalOrigin,port:String,data:SignalData,
    pub reply:mpsc::SyncSender<Result<Value>>,
}
#[derive(Clone)]
pub(crate) struct SignalSubmitter{
    run:String,tx:mpsc::SyncSender<PendingSignal>,
}
impl SignalSubmitter{
    pub fn new(run:String,tx:mpsc::SyncSender<PendingSignal>)->Self{Self{run,tx}}
    fn guarded(guard:OwnedTurnGuard)->(Arc<AtomicBool>,OwnedTurnGuard){
        let live=Arc::new(AtomicBool::new(true));let current=live.clone();
        (live,Arc::new(move||current.load(Ordering::Acquire)&&guard()))
    }
    pub fn native(&self,args:&Value,invocation:&NativeInvocation,guard:OwnedTurnGuard)->Result<Value>{
        let (live,guard)=Self::guarded(guard);
        let origin=VerifiedSignalOrigin::native(invocation,args,guard)?;
        self.submit(args,origin,live)
    }
    pub fn xml(&self,call:&XmlToolCall,permit:&LoopPermit,guard:OwnedTurnGuard)->Result<Value>{
        let (live,guard)=Self::guarded(guard);
        let origin=VerifiedSignalOrigin::xml(permit,call,guard)?;
        self.submit(&call.arguments,origin,live)
    }
    fn submit(&self,args:&Value,origin:VerifiedSignalOrigin,live:Arc<AtomicBool>)->Result<Value>{
        let (port,data)=litshop_plugins::signal_wire::parse(args)?;
        let data:SignalData=serde_json::from_value(data.clone()).map_err(|_|anyhow!("Invalid typed signal evidence"))?;
        let (tx,rx)=mpsc::sync_channel(1);
        let turn_guard=origin.guard_copy();
        let request=PendingSignal{run:self.run.clone(),origin,port:port.into(),data,reply:tx};
        ensure!(self.tx.try_send(request).is_ok(),"Signal scheduler unavailable");
        let deadline=Instant::now()+Duration::from_secs(15);
        loop{
            match rx.recv_timeout(Duration::from_millis(30)){
                Ok(result)=>return result,
                Err(mpsc::RecvTimeoutError::Disconnected)=>return Err(anyhow!("Signal receipt unavailable; do not replay")),
                Err(mpsc::RecvTimeoutError::Timeout) if Instant::now()>=deadline||!turn_guard()=>{
                    live.store(false,Ordering::Release);return Err(anyhow!("Signal receipt uncertain; do not replay"));
                },
                _=>{}
            }
        }
    }
}
pub(crate) fn commit(store:&mut StudyStore,project:&StudyProject,snapshot:&StudySnapshot,binding:&FrozenTaskBinding,
    request:PendingSignal,result_guard:&ResultGuard,guard:&dyn Fn()->bool)->Result<Value>{
    let run=request.run;
    ensure!(request.origin.current()&&guard(),"Signal source revoked");
    let source_id=binding.contract().task_id.to_string();
    let schedule=store.snapshot()?;
    let source=schedule.tasks.iter().find(|t|t.id==source_id&&t.status==crate::study_scheduler::TaskStatus::Running&&t.active_run.as_deref()==Some(run.as_str())).context("Signal source attempt stale")?;
    let declared=binding.contract().outputs.iter().find(|p|p.id==request.port&&p.schema==SignalSchema::handoff(p.schema.kind)).context("SignalPort unavailable or unsupported")?;
    let kind=match declared.schema.kind{SignalKind::ExperimentPlan=>HandoffKind::ExperimentPlan,SignalKind::Result=>HandoffKind::Result,SignalKind::Verification|SignalKind::VerificationFailed|SignalKind::VerificationSupported|SignalKind::VerificationInconclusive=>HandoffKind::Verification,SignalKind::Note=>HandoffKind::Evidence};
    let current=||guard()&&request.origin.current();
    let routes=PromptGraphRegistry::authorize_signal_fanout(project,snapshot,store,&source_id,&run,&request.port,&current)?;
    ensure!((1..=8).contains(&routes.len()),"SignalPort has no bounded target set");
    let mut entries=Vec::new();let mut destinations=Vec::new();
    for seal in routes{
        let route=seal.receipt();
        let target=schedule.tasks.iter().find(|t|t.id==route.target_task&&t.status==crate::study_scheduler::TaskStatus::Pending).context("Signal target is not pending")?;
        let payload=HandoffSubmission{idempotency_key:uuid::Uuid::new_v4().to_string(),
            source:HandoffEndpoint::Task{task_id:source_id.clone(),revision:source.revision,attempt_id:Some(run.clone())},
            target:HandoffEndpoint::Task{task_id:target.id.clone(),revision:target.revision,attempt_id:None},kind,
            summary:request.data.summary.clone(),references:request.data.references.clone(),artifacts:request.data.artifacts.clone(),
            remaining_todo_ids:request.data.remaining_todo_ids.clone(),verification:request.data.verification.clone()};
        destinations.push((route.target_task.clone(),route.input_slot.clone()));entries.push((seal,payload));
    }
    let receipts=store.enqueue_authorized_signal_batch(project,snapshot,request.origin,entries,result_guard,guard)?;
    Ok(json!({"output_port":request.port,"committed":true,"events":receipts.into_iter().zip(destinations).map(|(r,(task,input))|
        json!({"event_id":r.id,"sequence":r.sequence,"task_id":task,"input_slot":input})).collect::<Vec<_>>() }))
}
