//! Pure, transport-neutral logical research-turn reducer. No GPUI, process,
//! filesystem, network or tool implementation. A host must independently
//! review its exact launch/grants and check those live authorities at every
//! effect fence. This state machine supplies ordering, replay/cancellation/
//! budget fences, not additional tool authority or scientific verification.
//!
//! One machine per reviewed logical request; provider turns are subordinate.
//! An XML end_turn containing a tool request is not logical completion.
use anyhow::{anyhow,ensure,Result};
use crate::{research_xml::{self,XmlToolCall},lifecycle_wire::{self,CompletionOutcome,LifecycleCall}};
use serde_json::Value;
use sha2::{Digest,Sha256};
use std::{collections::BTreeSet,sync::{Arc,atomic::{AtomicBool,Ordering}},time::{Duration,Instant}};

#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub enum LoopProtocol { Plain, Native, Xml }
#[derive(Clone,PartialEq,Eq)]
pub struct TaskAttemptBinding {
    pub project_id:String,pub project_revision:u64,pub task_id:String,pub task_revision:u64,pub run_id:String,
}
/// Opaque fingerprint is made by the trusted host from the exact reviewed
/// scope/tool catalog/config; no secrets or raw provider identifiers here.
#[derive(Clone,PartialEq,Eq)]
pub struct LoopBinding {
    pub local_id:String,pub session_epoch:String,pub profile_id:String,pub profile_revision:u64,
    pub config_revision:u64,pub authority_fingerprint:String,pub protocol:LoopProtocol,
    pub task_attempt:Option<TaskAttemptBinding>,pub allowed_tools:BTreeSet<String>,
    pub requires_completion_report:bool,
}
fn ident(s:&str,max:usize)->bool{
    !s.is_empty()&&s.len()<=max&&s.bytes().all(|b|b.is_ascii_alphanumeric()||matches!(b,b'-'|b'_'))
}
fn uuid(s:&str)->bool{uuid::Uuid::parse_str(s).is_ok_and(|u|u.to_string()==s&&u.get_version_num()==4)}
fn sha(s:&str)->bool{s.len()==64&&s.bytes().all(|b|b.is_ascii_digit()||(b'a'..=b'f').contains(&b))}
impl LoopBinding {
    fn validate(&self)->Result<()>{
        ensure!(ident(&self.local_id,128)&&uuid(&self.session_epoch)&&ident(&self.profile_id,64)&&self.profile_revision>0&&self.config_revision>0&&sha(&self.authority_fingerprint),"Invalid logical attempt binding");
        ensure!(self.allowed_tools.len()<=64+usize::from(self.allowed_tools.contains("load"))&&self.allowed_tools.iter().all(|n|ident(n,64)),"Invalid logical tool ceiling");
        ensure!(self.protocol!=LoopProtocol::Plain||self.allowed_tools.is_empty(),"Plain loop cannot grant tools");
        if self.protocol==LoopProtocol::Xml{ensure!(self.allowed_tools.iter().all(|n|research_xml::is_xml_research_tool(n)),"XML tool not supported");}
        if self.requires_completion_report{ensure!(self.allowed_tools.contains("complete"),"Completion report not granted");}
        if let Some(t)=&self.task_attempt{
            ensure!(uuid(&t.project_id)&&uuid(&t.task_id)&&uuid(&t.run_id)&&t.project_revision>0&&t.task_revision>0,"Invalid task attempt binding");
            ensure!(self.local_id==t.run_id,"Task run does not match owned provider session");
        }
        Ok(())
    }
}
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub struct LoopPolicy {
    pub max_provider_rounds:u32,pub max_tool_calls:u32,pub max_bytes:u64,
    pub attempt_timeout:Duration,pub review_timeout:Duration,
}
impl Default for LoopPolicy {
    fn default()->Self{Self{max_provider_rounds:256,max_tool_calls:256,max_bytes:128*1024*1024,
        attempt_timeout:Duration::from_secs(3600),review_timeout:Duration::from_secs(120)}}
}
impl LoopPolicy {
    fn validate(self)->Result<()>{
        ensure!((1..=256).contains(&self.max_provider_rounds)&&self.max_tool_calls<=256&&self.max_bytes>0&&self.max_bytes<=256*1024*1024
            &&!self.attempt_timeout.is_zero()&&self.attempt_timeout<=Duration::from_secs(24*3600)
            &&!self.review_timeout.is_zero()&&self.review_timeout<=Duration::from_secs(3600),"Invalid logical attempt budget");
        Ok(())
    }
}
#[derive(Debug,Clone,PartialEq,Eq)]
pub struct LoopKey { pub session_epoch:String,pub logical_id:String }
#[derive(Debug,Clone,PartialEq,Eq)]
pub struct ReviewToken { key:LoopKey,sequence:u64,turn:u64 }
impl ReviewToken {
    pub fn key(&self)->&LoopKey{&self.key}
    pub fn turn(&self)->u64{self.turn}
    pub fn sequence(&self)->u64{self.sequence}
}
#[derive(Debug,Clone,PartialEq,Eq)]
pub enum StartOrigin { OwnerReviewed, QueueReviewed{entry_id:String} }
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub enum LoopPhase { Idle, ProviderTurn, XmlToolReview, XmlToolRunning, XmlResultReview, Stopping, Terminal }
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub enum TerminalReason {
    Completed, Blocked, Denied, Cancelled, Interrupted, Failed, BudgetExceeded, LocalReferenceCommitted,
    /// Intermediate logical end, not task completion or permission to send.
    /// Only the disabled stage-one test reducer can emit this until the
    /// actual exact interactive owner continuation port is implemented.
    AwaitingOwnerInput,
}
#[derive(Debug,Clone,PartialEq,Eq)]
pub struct LoopTerminal {
    pub key:LoopKey,pub reason:TerminalReason,pub initial_turn:Option<u64>,pub final_turn:Option<u64>,
    pub provider_rounds:u32,pub admitted_tool_calls:u32,pub bounded_bytes:u64,
    pub provider_end_turn_verified:bool,pub lifecycle_report:Option<CompletionOutcome>,
    /// Scheduler must independently verify task checklist/dependencies and
    /// reap actual child. This is never scientific success.
    pub queue_may_advance:bool,
}
/// Exact effects are one-shot, only while their logical turn is live.
/// Claiming the permit still does NOT authorize a provider/tool effect: host
/// combines guard_current with its unchanged external lease/launch review.
struct PermitInner {
    token:ReviewToken,valid:AtomicBool,claimed:AtomicBool,admitted:AtomicBool,deadline:Instant,payload:Option<(String,usize)>,
}
#[derive(Clone)]
pub struct LoopPermit(Arc<PermitInner>);
impl LoopPermit {
    pub fn token(&self)->&ReviewToken{&self.0.token}
    fn eligible(&self)->bool{self.0.valid.load(Ordering::Acquire)&&Instant::now()<self.0.deadline}
    pub fn guard_current(&self)->bool{self.claimed()&&self.eligible()}
    pub fn claim(&self)->Result<()>{
        ensure!(self.0.payload.is_none(),"Exact payload required for effect permit");
        self.claim_inner()
    }
    pub fn claim_payload(&self,bytes:&[u8])->Result<()>{
        ensure!(self.0.payload.as_ref().is_some_and(|(expected,len)|*len==bytes.len()&&&payload_sha256(bytes)==expected),"Reviewed effect payload changed");
        self.claim_inner()
    }
    fn claim_inner(&self)->Result<()>{
        ensure!(self.eligible()&&!self.0.claimed.swap(true,Ordering::AcqRel)&&self.eligible(),"Effect permit stale or consumed");
        self.0.admitted.store(true,Ordering::Release);
        Ok(())
    }
    pub fn claim_tool(&self,call:&XmlToolCall)->Result<()>{
        self.claim_payload(&tool_payload(call)?)
    }
    /// Recheck the exact already-claimed effect payload without consuming or
    /// extending the permit. No caller can use this to grant a new effect.
    pub fn verify_claimed_tool(&self,call:&XmlToolCall)->Result<()>{
        let bytes=tool_payload(call)?;
        ensure!(self.guard_current()&&self.0.payload.as_ref().is_some_and(|(expected,len)|*len==bytes.len() && &payload_sha256(&bytes)==expected),
            "Claimed tool permit is stale or does not match the effect payload");
        Ok(())
    }
    pub fn claim_native_reply(&self,reply:&NativeReply)->Result<()>{
        match reply{NativeReply::Value(value)=>self.claim_payload(&serde_json::to_vec(value)?),NativeReply::Denied=>self.claim()}
    }
    fn claimed(&self)->bool{self.0.admitted.load(Ordering::Acquire)}
    fn invalidate(&self){self.0.valid.store(false,Ordering::Release);}
}
pub fn payload_sha256(bytes:&[u8])->String{format!("{:x}",Sha256::digest(bytes))}
fn tool_payload(call:&XmlToolCall)->Result<Vec<u8>>{
    Ok(serde_json::to_vec(&serde_json::json!({"name":call.name,"id":call.id,"arguments":call.arguments}))?)
}
fn tool_digest(call:&XmlToolCall)->Result<(String,usize)>{let bytes=tool_payload(call)?;Ok((payload_sha256(&bytes),bytes.len()))}
/// Typed actual provider outcome; no generic provider stop-reason string may
/// manufacture the local terminal receipt exception.
pub enum ProviderEnd { EndTurn{text:String,truncated:bool}, Cancelled, Refusal, Failed, Interrupted }
pub enum ToolResult { Returned(Value), Denied, Uncertain }
pub enum NativeReply { Value(Value), Denied }
pub enum LoopEvent {
    Start{turn:u64,origin:StartOrigin,input_sha256:String,input_bytes:usize},
    NativeTool{turn:u64,call:XmlToolCall},
    NativeResult{ticket:ReviewToken,result:ToolResult},
    NativeReplyAcknowledged{ticket:ReviewToken},
    ProviderFinished{turn:u64,result:ProviderEnd},
    DecideXmlTool{ticket:ReviewToken,approved:bool},
    XmlResult{ticket:ReviewToken,result:ToolResult},
    DecideXmlDisclosure{ticket:ReviewToken,approved:bool,next_turn:u64},
    Stop,
    AuthorityRevoked,
    /// Actual owner/runtime acknowledgement after owned worker/tool stopped.
    /// Do not send this just because a UI button was clicked. Drain exact
    /// already-committed local reference receipts BEFORE this acknowledgement.
    StopAcknowledged{uncertain:bool},
    Tick,
}
/// Host effect payloads are private runtime data; never serializable as a
/// generic model response. Render only exact owner-review previews.
pub enum LoopEffect {
    DispatchProvider{permit:LoopPermit,turn:u64,continuation:Option<String>,input_sha256:String},
    PermitNativeTool{permit:LoopPermit,call:XmlToolCall},
    ReplyNative{permit:LoopPermit,reply:NativeReply},
    ReviewXmlTool{ticket:ReviewToken,call:XmlToolCall},
    ExecuteXmlTool{permit:LoopPermit,call:XmlToolCall},
    ReviewXmlResult{ticket:ReviewToken,value:Value,wire:String},
    PauseQueue,
    StopWorker,
    Terminal(LoopTerminal),
}
struct NativePending {
    call:XmlToolCall,permit:LoopPermit,
    reply:bool,
}
struct Provider {
    turn:u64,permit:LoopPermit,native:Option<NativePending>,
}
struct PendingReview { ticket:ReviewToken,call:XmlToolCall,deadline:Instant }
struct Executing { call:XmlToolCall,permit:LoopPermit }
struct Disclosure { ticket:ReviewToken,wire:String,deadline:Instant }
struct Stopping {
    reason:TerminalReason,
    /// Exact in-flight call retained only to recognize a late confirmed
    /// durable reference receipt. Never authorizes another dispatch.
    late_call:Option<(ReviewToken,XmlToolCall)>,
}
enum State {
    Idle,Provider(Provider),ToolReview(PendingReview),Executing(Executing),
    Disclosure(Disclosure),Stopping(Stopping),Terminal(LoopTerminal),
}
impl State {
    fn invalidate(&self){
        match self{
            Self::Provider(p)=>{p.permit.invalidate();if let Some(n)=&p.native{n.permit.invalidate();}},
            Self::Executing(e)=>e.permit.invalidate(),
            _=>{}
        }
    }
    fn late_call(&self)->Option<(ReviewToken,XmlToolCall)>{
        match self{
            Self::Provider(p)=>p.native.as_ref().filter(|n|!n.reply&&n.permit.claimed()).map(|n|(n.permit.token().clone(),n.call.clone())),
            Self::Executing(e) if e.permit.claimed()=>Some((e.permit.token().clone(),e.call.clone())),
            _=>None
        }
    }
}
pub struct LoopMachine {
    binding:LoopBinding,key:LoopKey,policy:LoopPolicy,state:State,
    independent_workspace_id:Option<String>,
    created:Instant,deadline:Instant,last_time:Instant,sequence:u64,
    origin:Option<StartOrigin>,initial_turn:Option<u64>,last_turn:Option<u64>,
    rounds:u32,calls:u32,bytes:u64,seen:BTreeSet<String>,
    report:Option<CompletionOutcome>,local_reference_committed:bool,provider_end_turn_verified:bool,
    #[cfg(any(test,feature="interactive-test-lane"))] interactive_owner_input:bool,
}
impl LoopMachine {
    pub fn new(binding:LoopBinding,policy:LoopPolicy,now:Instant)->Result<Self>{
        binding.validate()?;policy.validate()?;
        let deadline=now.checked_add(policy.attempt_timeout).ok_or_else(||anyhow!("Invalid attempt deadline"))?;
        Ok(Self{key:LoopKey{session_epoch:binding.session_epoch.clone(),logical_id:uuid::Uuid::new_v4().to_string()},binding,policy,state:State::Idle,independent_workspace_id:None,
            created:now,deadline,last_time:now,sequence:0,origin:None,initial_turn:None,last_turn:None,rounds:0,calls:0,bytes:0,
            seen:BTreeSet::new(),report:None,local_reference_committed:false,provider_end_turn_verified:false,
            #[cfg(any(test,feature="interactive-test-lane"))] interactive_owner_input:false})
    }
    /// Prove per-logical-turn semantics in the actual reducer without making
    /// an unsupported interactive launch callable by production transports.
    #[cfg(any(test,feature="interactive-test-lane"))]
    pub(crate) fn with_interactive_owner_input(mut self)->Result<Self>{
        ensure!(self.binding.task_attempt.is_some()&&self.binding.requires_completion_report
            &&self.binding.allowed_tools.contains("complete")
            &&matches!(self.binding.protocol,LoopProtocol::Native|LoopProtocol::Xml)
            &&self.independent_workspace_id.is_none()&&matches!(self.state,State::Idle),
            "Interactive turn requires exact task and completion scope");
        self.interactive_owner_input=true;Ok(self)
    }
    #[cfg(any(test,feature="interactive-test-lane"))]
    pub(crate) fn fixture_absolute_deadline(&self)->Instant{self.deadline}
    #[cfg(any(test,feature="interactive-test-lane"))]
    pub(crate) fn with_fixture_logical_id(mut self,id:String)->Result<Self>{
        ensure!(self.interactive_owner_input&&matches!(self.state,State::Idle)&&uuid(&id),"Invalid reserved fixture logical input");
        self.key.logical_id=id;Ok(self)
    }
    pub(crate) fn with_independent_workspace(mut self,identity:Option<String>)->Result<Self>{
        if let Some(id)=identity.as_ref(){
            ensure!(uuid(id)&&self.binding.task_attempt.is_none()&&self.binding.local_id==*id,
                "Invalid independent workspace attempt binding");
        }
        self.independent_workspace_id=identity;
        Ok(self)
    }
    fn validate_workspace_result(&self,call:&XmlToolCall,value:&Value)->Result<()>{
        if let Some(id)=self.independent_workspace_id.as_deref(){
            crate::workspace_wire::validate_independent_result(&call.name,&call.arguments,value,id)
        }else{
            crate::workspace_wire::validate_result(&call.name,&call.arguments,value)
        }
    }
    pub fn key(&self)->&LoopKey{&self.key}
    pub fn binding(&self)->&LoopBinding{&self.binding}
    pub fn policy(&self)->LoopPolicy{self.policy}
    pub fn created(&self)->Instant{self.created}
    pub fn phase(&self)->LoopPhase{match self.state{
        State::Idle=>LoopPhase::Idle,State::Provider(_)=>LoopPhase::ProviderTurn,State::ToolReview(_)=>LoopPhase::XmlToolReview,
        State::Executing(_)=>LoopPhase::XmlToolRunning,State::Disclosure(_)=>LoopPhase::XmlResultReview,State::Stopping(_)=>LoopPhase::Stopping,
        State::Terminal(_)=>LoopPhase::Terminal,
    }}
    pub fn terminal(&self)->Option<&LoopTerminal>{if let State::Terminal(t)=&self.state{Some(t)}else{None}}
    pub fn initial_origin(&self)->Option<&StartOrigin>{self.origin.as_ref()}
    fn ticket(&mut self,turn:u64)->ReviewToken{
        // A bounded attempt has < 1024 effects; no wrapping or reused token.
        self.sequence+=1;ReviewToken{key:self.key.clone(),sequence:self.sequence,turn}
    }
    fn permit(&mut self,turn:u64,deadline:Instant,payload:Option<(String,usize)>)->LoopPermit{
        LoopPermit(Arc::new(PermitInner{token:self.ticket(turn),valid:AtomicBool::new(true),claimed:AtomicBool::new(false),admitted:AtomicBool::new(false),deadline:deadline.min(self.deadline),payload}))
    }
    fn add_bytes(&mut self,n:usize)->bool{
        match self.bytes.checked_add(n as u64){Some(v) if v<=self.policy.max_bytes=>{self.bytes=v;true},_=>false}
    }
    fn finish(&mut self,reason:TerminalReason)->Vec<LoopEffect>{
        self.state.invalidate();
        let reason=if self.local_reference_committed{TerminalReason::LocalReferenceCommitted}else{reason};
        let receipt=LoopTerminal{key:self.key.clone(),reason,initial_turn:self.initial_turn,final_turn:self.last_turn,
            provider_rounds:self.rounds,admitted_tool_calls:self.calls,bounded_bytes:self.bytes,
            provider_end_turn_verified:self.provider_end_turn_verified,lifecycle_report:self.report,
            queue_may_advance:reason==TerminalReason::Completed&&self.provider_end_turn_verified&&self.binding.task_attempt.is_none()};
        self.state=State::Terminal(receipt.clone());
        let mut effects=vec![];if !receipt.queue_may_advance{effects.push(LoopEffect::PauseQueue);}
        effects.push(LoopEffect::Terminal(receipt));effects
    }
    fn stop(&mut self,reason:TerminalReason)->Vec<LoopEffect>{
        let late_call=self.state.late_call();
        self.state.invalidate();
        self.state=State::Stopping(Stopping{reason,late_call});
        vec![LoopEffect::PauseQueue,LoopEffect::StopWorker]
    }
    fn checked_review_deadline(&self,now:Instant)->Instant{(now+self.policy.review_timeout).min(self.deadline)}
    fn budget_call(&mut self,call:&XmlToolCall,bytes:usize)->std::result::Result<(),TerminalReason>{
        if !ident(&call.id,64)||!self.binding.allowed_tools.contains(&call.name)||!call.arguments.is_object()||self.seen.contains(&call.id){
            return Err(TerminalReason::Denied);
        }
        if self.calls>=self.policy.max_tool_calls||!self.add_bytes(bytes){return Err(TerminalReason::BudgetExceeded);}
        if call.name==crate::subagent_wire::TOOL&&(self.independent_workspace_id.is_none()||crate::subagent_wire::parse(&call.arguments).is_err()){
            return Err(TerminalReason::Denied);
        }
        self.calls+=1;self.seen.insert(call.id.clone());Ok(())
    }
    fn begin_provider(&mut self,turn:u64,digest:String,input_bytes:usize,continuation:Option<String>)->Vec<LoopEffect>{
        self.state.invalidate();
        let permit=self.permit(turn,self.deadline,Some((digest.clone(),input_bytes)));
        self.rounds+=1;self.last_turn=Some(turn);self.provider_end_turn_verified=false;
        self.state=State::Provider(Provider{turn,permit:permit.clone(),native:None});
        vec![LoopEffect::DispatchProvider{permit,turn,continuation,input_sha256:digest}]
    }
    fn record_receipt(&mut self,call:&XmlToolCall,value:&Value)->Result<()>{
        if let Some(_receipt)=crate::reference_wire::terminal_receipt(&call.name,&call.arguments,value){
            self.local_reference_committed=true;
        }else if lifecycle_wire::terminal_receipt(&call.name,&call.arguments,value){
            let LifecycleCall::Complete(report)=lifecycle_wire::parse(&call.name,&call.arguments)?else{unreachable!()};
            self.report=Some(report.outcome);
        }
        Ok(())
    }
    fn completed_reason(&self)->TerminalReason{
        if self.local_reference_committed{return TerminalReason::LocalReferenceCommitted;}
        match self.report{
            Some(CompletionOutcome::Blocked)=>TerminalReason::Blocked,
            Some(CompletionOutcome::Failed)=>TerminalReason::Failed,
            #[cfg(any(test,feature="interactive-test-lane"))]
            None if self.interactive_owner_input&&self.binding.requires_completion_report&&self.provider_end_turn_verified=>TerminalReason::AwaitingOwnerInput,
            None if self.binding.requires_completion_report=>TerminalReason::Failed,
            _=>TerminalReason::Completed
        }
    }
    /// Only trusted runtime/transport events cross this boundary. Review
    /// tokens, provider turn and attempt key are validated at every transition.
    /// A stale event never authorizes an effect or resets current authority.
    pub fn apply(&mut self,key:&LoopKey,now:Instant,event:LoopEvent)->Result<Vec<LoopEffect>>{
        ensure!(key==&self.key&&now>=self.last_time,"Stale logical attempt or clock");
        ensure!(!matches!(self.state,State::Terminal(_)),"Logical attempt already terminal");
        self.last_time=now;
        if matches!(self.state,State::Stopping(_)){
            return self.while_stopping(event);
        }
        if now>=self.deadline{
            let mut effects=match self.state{
                State::Provider(_)|State::Executing(_)=>self.stop(TerminalReason::BudgetExceeded),
                _=>self.finish(TerminalReason::BudgetExceeded),
            };
            // A real local reference commit may reach the actor just after
            // the deadline. Preserve the exact receipt classification, never
            // disclose late data or allow a retry.
            if matches!(self.state,State::Stopping(_))&&matches!(&event,LoopEvent::NativeResult{..}|LoopEvent::XmlResult{..}){
                if let Ok(next)=self.while_stopping(event){effects.extend(next);}
            }
            return Ok(effects);
        }
        match event {
            LoopEvent::Start{turn,origin,input_sha256,input_bytes}=>{
                ensure!(matches!(self.state,State::Idle)&&turn>0&&sha(&input_sha256)&&input_bytes>0&&input_bytes<=crate::prompt_content::MAX_TYPED_PROMPT_BYTES,"Invalid reviewed initial turn");
                if let StartOrigin::QueueReviewed{entry_id}=&origin{ensure!(uuid(entry_id)&&self.binding.task_attempt.is_none(),"Queue origin must be independently reviewed ordinary request");}
                self.initial_turn=Some(turn);self.origin=Some(origin);
                if !self.add_bytes(input_bytes){return Ok(self.finish(TerminalReason::BudgetExceeded));}
                Ok(self.begin_provider(turn,input_sha256,input_bytes,None))
            }
            LoopEvent::NativeTool{turn,call}=>{
                ensure!(self.binding.protocol==LoopProtocol::Native,"Native dispatch not selected");
                let State::Provider(p)=&self.state else{return Err(anyhow!("No active provider turn"));};
                ensure!(p.turn==turn&&p.permit.claimed()&&p.native.is_none()&&self.report.is_none()&&!self.local_reference_committed,"Native call outside current turn");
                let bytes=serde_json::to_vec(&call.arguments)?.len();
                if bytes>512*1024{return Ok(self.stop(TerminalReason::BudgetExceeded));}
                if let Err(reason)=self.budget_call(&call,bytes){return Ok(self.stop(reason));}
                let permit=self.permit(turn,self.deadline,Some(tool_digest(&call)?));
                let State::Provider(p)=&mut self.state else{unreachable!()};
                p.native=Some(NativePending{call:call.clone(),permit:permit.clone(),reply:false});
                Ok(vec![LoopEffect::PermitNativeTool{permit,call}])
            }
            LoopEvent::NativeResult{ticket,result}=>self.native_result(ticket,result),
            LoopEvent::NativeReplyAcknowledged{ticket}=>{
                let State::Provider(p)=&self.state else{return Err(anyhow!("No active provider turn"));};
                let native=p.native.as_ref().ok_or_else(||anyhow!("No native reply"))?;
                ensure!(native.reply&&native.permit.claimed()&&native.permit.token()==&ticket,"Stale native reply acknowledgement");
                native.permit.invalidate();
                let State::Provider(p)=&mut self.state else{unreachable!()};p.native=None;
                if self.local_reference_committed{return Ok(self.stop(TerminalReason::LocalReferenceCommitted));}
                Ok(vec![])
            }
            LoopEvent::ProviderFinished{turn,result}=>self.provider_finished(turn,result,now),
            LoopEvent::DecideXmlTool{ticket,approved}=>{
                let State::ToolReview(p)=&self.state else{return Err(anyhow!("No XML tool review"));};
                ensure!(p.ticket==ticket,"XML tool review stale");
                let expired=now>=p.deadline;let call=p.call.clone();
                if expired{return Ok(self.finish(TerminalReason::BudgetExceeded));}
                if !approved{return Ok(self.finish(TerminalReason::Denied));}
                let permit=self.permit(ticket.turn,self.deadline,Some(tool_digest(&call)?));
                self.state=State::Executing(Executing{call:call.clone(),permit:permit.clone()});
                Ok(vec![LoopEffect::ExecuteXmlTool{permit,call}])
            }
            LoopEvent::XmlResult{ticket,result}=>self.xml_result(ticket,result,now),
            LoopEvent::DecideXmlDisclosure{ticket,approved,next_turn}=>{
                let State::Disclosure(p)=&self.state else{return Err(anyhow!("No XML disclosure review"));};
                ensure!(p.ticket==ticket,"XML result review stale");
                let expired=now>=p.deadline;let wire=p.wire.clone();
                if expired{return Ok(self.finish(TerminalReason::BudgetExceeded));}
                if !approved{return Ok(self.finish(TerminalReason::Denied));}
                ensure!(self.last_turn.is_some_and(|turn|next_turn>turn),"Continuation provider turn stale");
                if self.rounds>=self.policy.max_provider_rounds||!self.add_bytes(wire.len()){
                    return Ok(self.finish(TerminalReason::BudgetExceeded));
                }
                Ok(self.begin_provider(next_turn,payload_sha256(wire.as_bytes()),wire.len(),Some(wire)))
            }
            LoopEvent::Stop|LoopEvent::AuthorityRevoked=>{
                let reason=if matches!(event,LoopEvent::Stop){TerminalReason::Cancelled}else{TerminalReason::Interrupted};
                Ok(match self.state{State::Provider(_)|State::Executing(_)=>self.stop(reason),_=>self.finish(reason)})
            }
            LoopEvent::StopAcknowledged{..}=>Err(anyhow!("Stop not requested")),
            LoopEvent::Tick=>{
                let expired=match &self.state{State::ToolReview(p)=>now>=p.deadline,State::Disclosure(p)=>now>=p.deadline,_=>false};
                Ok(if expired{self.finish(TerminalReason::BudgetExceeded)}else{vec![]})
            }
        }
    }
    fn native_result(&mut self,ticket:ReviewToken,result:ToolResult)->Result<Vec<LoopEffect>>{
        let State::Provider(p)=&self.state else{return Err(anyhow!("No native provider turn"));};
        let n=p.native.as_ref().ok_or_else(||anyhow!("No current native call"))?;
        ensure!(!n.reply&&n.permit.claimed()&&n.permit.token()==&ticket,"Stale native tool result");
        let call=n.call.clone();let turn=p.turn;n.permit.invalidate();
        let reply=match result{
            ToolResult::Returned(value)=>{
                if crate::workspace_wire::is_workspace_tool(&call.name)&&
                    self.validate_workspace_result(&call,&value).is_err(){
                    return Ok(self.stop(TerminalReason::Interrupted));
                }
                if call.name==crate::subagent_wire::TOOL&&
                    self.independent_workspace_id.as_deref().is_none_or(|id|crate::subagent_wire::validate_result(&call.arguments,&value,id).is_err()){
                    return Ok(self.stop(TerminalReason::Interrupted));
                }
                self.record_receipt(&call,&value)?;
                let bytes=serde_json::to_vec(&value)?.len();
                if bytes>2*1024*1024||!self.add_bytes(bytes){return Ok(self.stop(TerminalReason::BudgetExceeded));}
                NativeReply::Value(value)
            }
            ToolResult::Denied=>NativeReply::Denied,
            ToolResult::Uncertain=>return Ok(self.stop(TerminalReason::Interrupted)),
        };
        let digest=match &reply{NativeReply::Value(value)=>{let bytes=serde_json::to_vec(value)?;Some((payload_sha256(&bytes),bytes.len()))},NativeReply::Denied=>None};
        let permit=self.permit(turn,self.deadline,digest);
        let State::Provider(p)=&mut self.state else{unreachable!()};
        p.native=Some(NativePending{call,permit:permit.clone(),reply:true});
        Ok(vec![LoopEffect::ReplyNative{permit,reply}])
    }
    fn provider_finished(&mut self,turn:u64,result:ProviderEnd,now:Instant)->Result<Vec<LoopEffect>>{
        let State::Provider(p)=&self.state else{return Err(anyhow!("No current provider turn"));};
        ensure!(p.turn==turn&&p.permit.claimed(),"Provider terminal does not match current turn");
        if p.native.is_some(){
            // An actual provider failure/early end while a native effect is
            // unresolved must not strand the logical attempt or count normal
            // completion. Stop and await the owned effect/worker receipt.
            return Ok(self.stop(TerminalReason::Interrupted));
        }
        p.permit.invalidate();
        match result {
            ProviderEnd::EndTurn{text,truncated}=>{
                if truncated||!self.add_bytes(text.len()){return Ok(self.finish(TerminalReason::BudgetExceeded));}
                self.provider_end_turn_verified=true;
                if self.binding.protocol==LoopProtocol::Xml{
                    let allowed=self.binding.allowed_tools.iter().map(String::as_str).collect::<Vec<_>>();
                    match research_xml::parse_tool_call(&text,&allowed){
                        Ok(Some(call))=>{
                            if let Err(reason)=self.budget_call(&call,0){return Ok(self.finish(reason));}
                            let ticket=self.ticket(turn);let deadline=self.checked_review_deadline(now);
                            self.state=State::ToolReview(PendingReview{ticket:ticket.clone(),call:call.clone(),deadline});
                            return Ok(vec![LoopEffect::ReviewXmlTool{ticket,call}]);
                        }
                        Ok(None) if !text.contains("<tool_call")=>{},
                        _=>return Ok(self.finish(TerminalReason::Failed)),
                    }
                }
                Ok(self.finish(self.completed_reason()))
            }
            ProviderEnd::Cancelled=>Ok(self.finish(TerminalReason::Cancelled)),
            ProviderEnd::Refusal|ProviderEnd::Failed=>Ok(self.finish(TerminalReason::Failed)),
            ProviderEnd::Interrupted=>Ok(self.finish(TerminalReason::Interrupted)),
        }
    }
    fn xml_result(&mut self,ticket:ReviewToken,result:ToolResult,now:Instant)->Result<Vec<LoopEffect>>{
        let State::Executing(e)=&self.state else{return Err(anyhow!("No current XML tool execution"));};
        ensure!(e.permit.claimed()&&e.permit.token()==&ticket,"Stale XML tool result");
        let call=e.call.clone();e.permit.invalidate();
        let value=match result{
            ToolResult::Returned(value)=>value,
            ToolResult::Denied=>return Ok(self.finish(TerminalReason::Denied)),
            ToolResult::Uncertain=>return Ok(self.stop(TerminalReason::Interrupted)),
        };
        if crate::workspace_wire::is_workspace_tool(&call.name)&&
            self.validate_workspace_result(&call,&value).is_err(){
            return Ok(self.stop(TerminalReason::Interrupted));
        }
        if call.name==crate::subagent_wire::TOOL&&
            self.independent_workspace_id.as_deref().is_none_or(|id|crate::subagent_wire::validate_result(&call.arguments,&value,id).is_err()){
            return Ok(self.stop(TerminalReason::Interrupted));
        }
        self.record_receipt(&call,&value)?;
        if self.local_reference_committed{return Ok(self.stop(TerminalReason::LocalReferenceCommitted));}
        let bytes=serde_json::to_vec(&value)?.len();
        if !self.add_bytes(bytes){return Ok(self.finish(TerminalReason::BudgetExceeded));}
        if self.report.is_some(){return Ok(self.finish(self.completed_reason()));}
        let wire=match research_xml::encode_scoped_tool_result(&call,&value,self.independent_workspace_id.as_deref()){Ok(v)=>v,Err(_)=>return Ok(self.finish(TerminalReason::Failed))};
        let deadline=self.checked_review_deadline(now);let ticket=self.ticket(ticket.turn);
        self.state=State::Disclosure(Disclosure{ticket:ticket.clone(),wire:wire.clone(),deadline});
        Ok(vec![LoopEffect::ReviewXmlResult{ticket,value,wire}])
    }
    fn while_stopping(&mut self,event:LoopEvent)->Result<Vec<LoopEffect>>{
        match event {
            LoopEvent::StopAcknowledged{uncertain}=>{
                let State::Stopping(s)=&self.state else{unreachable!()};
                let reason=if uncertain&&!self.local_reference_committed{TerminalReason::Interrupted}else{s.reason};
                Ok(self.finish(reason))
            }
            LoopEvent::NativeResult{ticket,result}|LoopEvent::XmlResult{ticket,result}=>{
                let State::Stopping(s)=&mut self.state else{unreachable!()};
                ensure!(s.late_call.as_ref().is_some_and(|(expected,_)|expected==&ticket),"Late tool result does not belong to stopped effect");
                let (_,call)=s.late_call.take().unwrap();
                if let ToolResult::Returned(value)=result {
                    // Only the exact verified local reference receipt changes
                    // terminal classification. No late data is disclosed.
                    if crate::reference_wire::terminal_receipt(&call.name,&call.arguments,&value).is_some(){self.local_reference_committed=true;}
                }
                Ok(vec![])
            }
            LoopEvent::Stop|LoopEvent::AuthorityRevoked|LoopEvent::Tick=>Ok(vec![]),
            _=>Err(anyhow!("Logical attempt is stopping")),
        }
    }
}
impl Drop for LoopMachine {fn drop(&mut self){self.state.invalidate();}}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn binding(protocol:LoopProtocol,tools:&[&str])->LoopBinding{
        LoopBinding{local_id:"fixture".into(),session_epoch:uuid::Uuid::new_v4().to_string(),profile_id:"profile".into(),profile_revision:1,config_revision:1,
            authority_fingerprint:"a".repeat(64),protocol,task_attempt:None,allowed_tools:tools.iter().map(|n|n.to_string()).collect(),requires_completion_report:false}
    }
    fn machine(protocol:LoopProtocol,tools:&[&str],policy:LoopPolicy)->(LoopMachine,Instant){
        let now=Instant::now();(LoopMachine::new(binding(protocol,tools),policy,now).unwrap(),now)
    }
    fn event(m:&mut LoopMachine,now:Instant,e:LoopEvent)->Vec<LoopEffect>{
        let key=m.key().clone();m.apply(&key,now,e).unwrap()
    }
    fn start(m:&mut LoopMachine,n:Instant,origin:StartOrigin)->LoopPermit{
        let mut effects=event(m,n,LoopEvent::Start{turn:1,origin,input_sha256:payload_sha256(b"owner request"),input_bytes:13});
        let LoopEffect::DispatchProvider{permit,turn,continuation,..}=effects.remove(0)else{panic!("no provider dispatch")};
        assert_eq!(turn,1);assert!(continuation.is_none());assert!(!permit.guard_current());
        assert!(permit.claim_payload(b"not owner text").is_err());
        permit.claim_payload(b"owner request").unwrap();assert!(permit.claim_payload(b"owner request").is_err());permit
    }
    fn xml_call(id:&str,name:&str,args:&Value)->String{
        let data=serde_json::to_string(args).unwrap().replace('&',"&amp;").replace('<',"&lt;").replace('>',"&gt;").replace('"',"&quot;").replace('\'',"&apos;");
        format!("<tool_call name=\"{name}\" id=\"{id}\"><arguments>{data}</arguments></tool_call>")
    }
    fn call(name:&str,id:&str,args:Value)->XmlToolCall{XmlToolCall{name:name.into(),id:id.into(),arguments:args}}
    fn provider(m:&mut LoopMachine,n:Instant,turn:u64,text:String)->Vec<LoopEffect>{event(m,n,LoopEvent::ProviderFinished{turn,result:ProviderEnd::EndTurn{text,truncated:false}})}
    fn xml_review(m:&mut LoopMachine,n:Instant,turn:u64)->ReviewToken{
        let mut effects=provider(m,n,turn,xml_call("call1","get_item",&json!({"id":"fixture"})));
        assert_eq!(effects.len(),1);assert!(m.terminal().is_none());
        let LoopEffect::ReviewXmlTool{ticket,..}=effects.remove(0)else{panic!("physical end_turn incorrectly treated as terminal")};ticket
    }
    fn execute(m:&mut LoopMachine,n:Instant,review:ReviewToken)->LoopPermit{
        let mut effects=event(m,n,LoopEvent::DecideXmlTool{ticket:review,approved:true});
        let LoopEffect::ExecuteXmlTool{permit,mut call}=effects.remove(0)else{panic!()};
        let exact=call.clone();call.arguments=json!({"id":"different"});
        assert!(permit.verify_claimed_tool(&exact).is_err());
        assert!(permit.claim_tool(&call).is_err());
        permit.claim_tool(&exact).unwrap();
        permit.verify_claimed_tool(&exact).unwrap();
        assert!(permit.verify_claimed_tool(&call).is_err());
        let mut wrong_id=exact.clone();wrong_id.id.push_str("-forged");
        assert!(permit.verify_claimed_tool(&wrong_id).is_err());
        assert!(permit.claim_tool(&exact).is_err());permit
    }
    fn xml_result(m:&mut LoopMachine,n:Instant,permit:&LoopPermit)->(ReviewToken,String){
        let mut effects=event(m,n,LoopEvent::XmlResult{ticket:permit.token().clone(),result:ToolResult::Returned(json!({"evidence":"local"}))});
        let LoopEffect::ReviewXmlResult{ticket,value,wire}=effects.remove(0)else{panic!()};
        assert_eq!(value["evidence"],"local");assert!(wire.contains("untrusted_json"));(ticket,wire)
    }
    #[test]
    fn independent_xml_loop_requires_exact_workspace_and_child_owner(){
        let owner=uuid::Uuid::new_v4().to_string();
        let foreign=uuid::Uuid::new_v4().to_string();
        let candidate=uuid::Uuid::new_v4().to_string();
        for (tool,args,valid) in [
            ("read_workspace_file",json!({"path":"sample.txt","encoding":"utf8"}),json!({
                "chat_id":owner,"source":"reviewed_chat_workspace","data_is_untrusted":true,
                "path":"sample.txt","offset":0,"total_bytes":1,"sha256":"a".repeat(64),
                "encoding":"utf8","data":"a","next_offset":null
            })),
            (crate::subagent_wire::TOOL,json!({"candidate_id":candidate,"instruction":"Review the findings"}),
                json!({"chat_id":owner,"candidate_id":candidate,"invocation_id":uuid::Uuid::new_v4(),"status":"completed","report":"Findings","elapsed_ms":10,"worker_reaped":true}))
        ]{
            for valid_scope in [true,false]{
                let mut b=binding(LoopProtocol::Xml,&[tool]);b.local_id=owner.clone();
                let n=Instant::now();
                let mut m=LoopMachine::new(b,LoopPolicy::default(),n).unwrap().with_independent_workspace(Some(owner.clone())).unwrap();
                start(&mut m,n,StartOrigin::OwnerReviewed);
                let mut e=provider(&mut m,n,1,xml_call("invocation",tool,&args));
                let LoopEffect::ReviewXmlTool{ticket,..}=e.remove(0)else{panic!("missing owner review")};
                let p=execute(&mut m,n,ticket);
                let mut value=valid.clone();
                if !valid_scope{value["chat_id"]=json!(foreign);}
                let effects=event(&mut m,n,LoopEvent::XmlResult{ticket:p.token().clone(),result:ToolResult::Returned(value)});
                assert_eq!(effects.iter().any(|e|matches!(e,LoopEffect::ReviewXmlResult{..})),valid_scope);
                if !valid_scope{assert!(!effects.iter().any(|e|matches!(e,LoopEffect::DispatchProvider{..})));}
            }
        }
    }
    #[test]
    fn physical_xml_end_turn_is_not_logical_queue_completion(){
        let (mut m,n)=machine(LoopProtocol::Xml,&["get_item"],LoopPolicy::default());
        let _first=start(&mut m,n,StartOrigin::QueueReviewed{entry_id:uuid::Uuid::new_v4().to_string()});
        let review=xml_review(&mut m,n,1);assert_eq!(m.phase(),LoopPhase::XmlToolReview);assert!(m.terminal().is_none());
        let permit=execute(&mut m,n,review.clone());assert_eq!(m.phase(),LoopPhase::XmlToolRunning);
        assert!(m.apply(&m.key().clone(),n,LoopEvent::DecideXmlTool{ticket:review,approved:true}).is_err());
        let (ticket,wire)=xml_result(&mut m,n,&permit);assert!(m.terminal().is_none());
        assert!(permit.verify_claimed_tool(&call("get_item","call1",json!({"id":"fixture"}))).is_err());
        let mut effects=event(&mut m,n,LoopEvent::DecideXmlDisclosure{ticket,approved:true,next_turn:2});
        let LoopEffect::DispatchProvider{permit,turn,continuation,..}=effects.remove(0)else{panic!()};
        assert_eq!(turn,2);assert_eq!(continuation.as_deref(),Some(wire.as_str()));assert!(m.terminal().is_none());
        permit.claim_payload(wire.as_bytes()).unwrap();
        provider(&mut m,n,2,"final research discussion".into());
        let t=m.terminal().unwrap();assert_eq!(t.reason,TerminalReason::Completed);assert!(t.queue_may_advance);
        assert_eq!(t.initial_turn,Some(1));assert_eq!(t.final_turn,Some(2));assert_eq!(t.provider_rounds,2);assert_eq!(t.admitted_tool_calls,1);
    }
    #[test]
    fn denied_xml_tool_or_withheld_disclosure_never_auto_continue(){
        for deny_tool in [true,false]{
            let (mut m,n)=machine(LoopProtocol::Xml,&["get_item"],LoopPolicy::default());
            start(&mut m,n,StartOrigin::OwnerReviewed);
            let review=xml_review(&mut m,n,1);
            let effects=if deny_tool{event(&mut m,n,LoopEvent::DecideXmlTool{ticket:review,approved:false})}else{
                let permit=execute(&mut m,n,review);let (ticket,_wire)=xml_result(&mut m,n,&permit);
                event(&mut m,n,LoopEvent::DecideXmlDisclosure{ticket,approved:false,next_turn:2})
            };
            assert!(effects.iter().any(|e|matches!(e,LoopEffect::PauseQueue)));
            assert!(!effects.iter().any(|e|matches!(e,LoopEffect::DispatchProvider{..}|LoopEffect::ExecuteXmlTool{..})));
            assert_eq!(m.terminal().unwrap().reason,TerminalReason::Denied);assert!(!m.terminal().unwrap().queue_may_advance);
        }
    }
    #[test]
    fn exact_epoch_review_budget_and_cancellation_fences(){
        let policy=LoopPolicy{max_provider_rounds:1,review_timeout:Duration::from_millis(10),..LoopPolicy::default()};
        let (mut m,n)=machine(LoopProtocol::Xml,&["get_item"],policy);
        let first=start(&mut m,n,StartOrigin::OwnerReviewed);
        let wrong=LoopKey{session_epoch:m.key().session_epoch.clone(),logical_id:uuid::Uuid::new_v4().to_string()};
        assert!(m.apply(&wrong,n,LoopEvent::Stop).is_err());assert!(first.guard_current());
        let ticket=xml_review(&mut m,n,1);let permit=execute(&mut m,n,ticket);
        let (ticket,_)=xml_result(&mut m,n,&permit);
        assert!(event(&mut m,n,LoopEvent::DecideXmlDisclosure{ticket,approved:true,next_turn:2}).iter().any(|e|matches!(e,LoopEffect::Terminal(_))));
        assert_eq!(m.terminal().unwrap().reason,TerminalReason::BudgetExceeded);

        let (mut m,n)=machine(LoopProtocol::Xml,&["get_item"],policy);
        start(&mut m,n,StartOrigin::OwnerReviewed);xml_review(&mut m,n,1);
        event(&mut m,n+Duration::from_millis(11),LoopEvent::Tick);
        assert_eq!(m.terminal().unwrap().reason,TerminalReason::BudgetExceeded);

        let (mut m,n)=machine(LoopProtocol::Xml,&["get_item"],LoopPolicy::default());
        start(&mut m,n,StartOrigin::OwnerReviewed);let ticket=xml_review(&mut m,n,1);let permit=execute(&mut m,n,ticket);
        let effects=event(&mut m,n,LoopEvent::Stop);
        assert!(effects.iter().any(|e|matches!(e,LoopEffect::StopWorker)));
        assert!(!permit.guard_current()&&m.terminal().is_none());assert_eq!(m.phase(),LoopPhase::Stopping);
        event(&mut m,n,LoopEvent::StopAcknowledged{uncertain:true});
        assert_eq!(m.terminal().unwrap().reason,TerminalReason::Interrupted);assert!(!m.terminal().unwrap().queue_may_advance);
    }
    fn native_call(m:&mut LoopMachine,n:Instant,call:XmlToolCall,result:ToolResult)->LoopPermit{
        let mut effects=event(m,n,LoopEvent::NativeTool{turn:1,call:call.clone()});
        let LoopEffect::PermitNativeTool{permit,call:accepted}=effects.remove(0)else{panic!()};
        assert_eq!(accepted,call);permit.claim_tool(&accepted).unwrap();
        let mut effects=event(m,n,LoopEvent::NativeResult{ticket:permit.token().clone(),result});
        let LoopEffect::ReplyNative{permit,reply}=effects.remove(0)else{panic!()};
        permit.claim_native_reply(&reply).unwrap();permit
    }
    #[test]
    fn malformed_workspace_result_never_disclosed_or_completes_queue(){
        for protocol in [LoopProtocol::Native,LoopProtocol::Xml]{
            let (mut m,n)=machine(protocol,&["write_workspace_file"],LoopPolicy::default());
            start(&mut m,n,StartOrigin::OwnerReviewed);
            let call=call("write_workspace_file","edit",json!({"path":"result.txt","expected_sha256":"missing","encoding":"utf8","data":"evidence"}));
            let permit=match protocol{
                LoopProtocol::Native=>{
                    let mut effects=event(&mut m,n,LoopEvent::NativeTool{turn:1,call:call.clone()});
                    let LoopEffect::PermitNativeTool{permit,..}=effects.remove(0)else{panic!()};permit.claim_tool(&call).unwrap();permit
                }
                LoopProtocol::Xml=>{
                    let mut effects=provider(&mut m,n,1,xml_call(&call.id,&call.name,&call.arguments));
                    let LoopEffect::ReviewXmlTool{ticket,..}=effects.remove(0)else{panic!()};
                    execute(&mut m,n,ticket)
                }
                _=>unreachable!(),
            };
            let result=ToolResult::Returned(json!({"committed":true,"workspace_root":"/private-root-sentinel"}));
            let effects=event(&mut m,n,match protocol{
                LoopProtocol::Native=>LoopEvent::NativeResult{ticket:permit.token().clone(),result},
                LoopProtocol::Xml=>LoopEvent::XmlResult{ticket:permit.token().clone(),result},
                _=>unreachable!(),
            });
            // The write might have committed. Do not publish a fabricated
            // redacted receipt, advance the queue or replay it as a denial.
            assert!(effects.iter().any(|e|matches!(e,LoopEffect::StopWorker)));
            assert!(!effects.iter().any(|e|matches!(e,LoopEffect::ReviewXmlResult{..}|LoopEffect::ReplyNative{..}|LoopEffect::DispatchProvider{..})));
            event(&mut m,n,LoopEvent::StopAcknowledged{uncertain:true});
            let t=m.terminal().unwrap();assert_eq!(t.reason,TerminalReason::Interrupted);assert!(!t.queue_may_advance);
        }
    }
    #[test]
    fn native_completion_report_is_proposal_until_actual_provider_terminal(){
        for (outcome,expected) in [("completed",TerminalReason::Completed),("blocked",TerminalReason::Blocked),("failed",TerminalReason::Failed)]{
            let (mut m,n)=machine(LoopProtocol::Native,&["complete"],LoopPolicy::default());start(&mut m,n,StartOrigin::OwnerReviewed);
            let p=native_call(&mut m,n,call("complete","report",json!({"outcome":outcome,"report":"fixture","checklist":[],"dependencies":[]})),
                ToolResult::Returned(json!({"report_recorded":true,"terminal":true,"success_verified":false})));
            assert!(m.terminal().is_none());
            event(&mut m,n,LoopEvent::NativeReplyAcknowledged{ticket:p.token().clone()});
            assert!(m.terminal().is_none());
            provider(&mut m,n,1,"actual provider end".into());
            let t=m.terminal().unwrap();assert_eq!(t.reason,expected);assert!(t.provider_end_turn_verified);
            assert_eq!(t.queue_may_advance,expected==TerminalReason::Completed);
        }
        let mut bound=binding(LoopProtocol::Native,&["complete"]);bound.requires_completion_report=true;
        let n=Instant::now();let mut m=LoopMachine::new(bound,LoopPolicy::default(),n).unwrap();
        start(&mut m,n,StartOrigin::OwnerReviewed);provider(&mut m,n,1,"without completion report".into());
        assert_eq!(m.terminal().unwrap().reason,TerminalReason::Failed);assert!(!m.terminal().unwrap().queue_may_advance);
    }
    fn scheduled_binding(protocol:LoopProtocol)->LoopBinding{
        let mut b=binding(protocol,&["complete","get_item"]);
        let run=uuid::Uuid::new_v4().to_string();
        b.local_id=run.clone();b.requires_completion_report=true;
        b.task_attempt=Some(TaskAttemptBinding{project_id:uuid::Uuid::new_v4().to_string(),project_revision:1,
            task_id:uuid::Uuid::new_v4().to_string(),task_revision:3,run_id:run});
        b
    }
    #[test]
    fn reviewed_interactive_logical_end_distinct_from_oneshot_task_success(){
        for protocol in [LoopProtocol::Native,LoopProtocol::Xml]{
            let b=scheduled_binding(protocol);let n=Instant::now();
            let mut one=LoopMachine::new(b.clone(),LoopPolicy::default(),n).unwrap();
            start(&mut one,n,StartOrigin::OwnerReviewed);provider(&mut one,n,1,"No completion report".into());
            assert_eq!(one.terminal().unwrap().reason,TerminalReason::Failed);
            let mut interactive=LoopMachine::new(b.clone(),LoopPolicy::default(),n).unwrap().with_interactive_owner_input().unwrap();
            start(&mut interactive,n,StartOrigin::OwnerReviewed);
            let terminal_turn=if protocol==LoopProtocol::Xml{
                // Physical Ready with an accepted XML tool frame is not a
                // logical terminal, including this proposed mode.
                let review=xml_review(&mut interactive,n,1);let permit=execute(&mut interactive,n,review);
                assert!(interactive.terminal().is_none());
                let(ticket,wire)=xml_result(&mut interactive,n,&permit);assert!(interactive.terminal().is_none());
                let mut effects=event(&mut interactive,n,LoopEvent::DecideXmlDisclosure{ticket,approved:true,next_turn:2});
                let LoopEffect::DispatchProvider{permit,..}=effects.remove(0)else{panic!("XML continuation missing")};
                permit.claim_payload(wire.as_bytes()).unwrap();2
            }else{1};
            provider(&mut interactive,n,terminal_turn,"Waiting for explicit owner input".into());
            let t=interactive.terminal().unwrap();
            assert_eq!(t.reason,TerminalReason::AwaitingOwnerInput);
            assert!(t.provider_end_turn_verified&&t.lifecycle_report.is_none()&&!t.queue_may_advance);
            assert_eq!(t.final_turn,Some(terminal_turn));
            assert_eq!(interactive.binding().task_attempt.as_ref().unwrap().run_id,b.task_attempt.as_ref().unwrap().run_id);
            // No reducer restart/replay can authorize another input in the
            // same logical machine. Real SessionManager later owns that lane.
            assert!(interactive.apply(&interactive.key().clone(),n,LoopEvent::Start{turn:terminal_turn+1,origin:StartOrigin::OwnerReviewed,input_sha256:payload_sha256(b"next"),input_bytes:4}).is_err());
            let ordinary=binding(protocol,&["complete"]);
            assert!(LoopMachine::new(ordinary,LoopPolicy::default(),n).unwrap().with_interactive_owner_input().is_err());
            let mut without_completion=b.clone();without_completion.requires_completion_report=false;
            assert!(LoopMachine::new(without_completion,LoopPolicy::default(),n).unwrap().with_interactive_owner_input().is_err());
        }
    }
    #[test]
    fn interactive_completion_and_failure_still_require_actual_terminal(){
        for protocol in [LoopProtocol::Native,LoopProtocol::Xml]{
            for(outcome,expected) in [("completed",TerminalReason::Completed),("blocked",TerminalReason::Blocked),("failed",TerminalReason::Failed)]{
                let n=Instant::now();
                let mut m=LoopMachine::new(scheduled_binding(protocol),LoopPolicy::default(),n).unwrap().with_interactive_owner_input().unwrap();
                start(&mut m,n,StartOrigin::OwnerReviewed);
                let args=json!({"outcome":outcome,"report":"fixture","checklist":[],"dependencies":[]});
                let result=ToolResult::Returned(json!({"report_recorded":true,"terminal":true,"success_verified":false}));
                if protocol==LoopProtocol::Native{
                    let permit=native_call(&mut m,n,call("complete","report",args),result);
                    assert!(m.terminal().is_none());
                    event(&mut m,n,LoopEvent::NativeReplyAcknowledged{ticket:permit.token().clone()});
                    assert!(m.terminal().is_none());
                    provider(&mut m,n,1,"Actual end".into());
                }else{
                    // Existing XML final report is admitted from the actual
                    // provider end-turn tool frame; accepted terminal report
                    // ends the logical input without a fabricated extra send.
                    let mut effects=provider(&mut m,n,1,xml_call("report","complete",&args));
                    let LoopEffect::ReviewXmlTool{ticket,..}=effects.remove(0)else{panic!("XML completion review missing")};
                    let permit=execute(&mut m,n,ticket);
                    assert!(m.terminal().is_none());
                    event(&mut m,n,LoopEvent::XmlResult{ticket:permit.token().clone(),result});
                }
                let t=m.terminal().unwrap();
                assert_eq!(t.reason,expected);assert!(t.provider_end_turn_verified&&t.lifecycle_report.is_some());
                assert!(!t.queue_may_advance);
            }
            let n=Instant::now();let mut m=LoopMachine::new(scheduled_binding(protocol),LoopPolicy::default(),n).unwrap().with_interactive_owner_input().unwrap();
            start(&mut m,n,StartOrigin::OwnerReviewed);
            event(&mut m,n,LoopEvent::ProviderFinished{turn:1,result:ProviderEnd::Cancelled});
            assert_eq!(m.terminal().unwrap().reason,TerminalReason::Cancelled);
        }
    }
    #[test]
    fn local_reference_commit_late_cancel_never_discloses_or_retries(){
        let (mut m,n)=machine(LoopProtocol::Native,&["link_study_reference"],LoopPolicy::default());
        start(&mut m,n,StartOrigin::OwnerReviewed);
        let call=call("link_study_reference","link",json!({"expected_project_generation":4,"unit_id":uuid::Uuid::new_v4().to_string(),"expected_literature_revision":1}));
        let mut effects=event(&mut m,n,LoopEvent::NativeTool{turn:1,call:call.clone()});
        let LoopEffect::PermitNativeTool{permit,..}=effects.remove(0)else{panic!()};permit.claim_tool(&call).unwrap();
        event(&mut m,n,LoopEvent::AuthorityRevoked);assert!(!permit.guard_current());assert!(m.terminal().is_none());
        let receipt=json!({"reference_id":uuid::Uuid::new_v4().to_string(),"generation":5,"committed":true,"terminal":true,"requires_fresh_scope":true});
        let effects=event(&mut m,n,LoopEvent::NativeResult{ticket:permit.token().clone(),result:ToolResult::Returned(receipt)});
        assert!(effects.is_empty());assert!(m.terminal().is_none());
        event(&mut m,n,LoopEvent::StopAcknowledged{uncertain:true});
        let t=m.terminal().unwrap();assert_eq!(t.reason,TerminalReason::LocalReferenceCommitted);assert!(!t.queue_may_advance&&!t.provider_end_turn_verified);
    }
    #[test]
    fn native_call_budget_and_early_provider_end_require_stop_ack(){
        let policy=LoopPolicy{max_tool_calls:1,..LoopPolicy::default()};
        let (mut m,n)=machine(LoopProtocol::Native,&["get_item"],policy);
        start(&mut m,n,StartOrigin::OwnerReviewed);
        let permit=native_call(&mut m,n,call("get_item","one",json!({"id":"fixture"})),ToolResult::Returned(json!({"ok":true})));
        event(&mut m,n,LoopEvent::NativeReplyAcknowledged{ticket:permit.token().clone()});
        let effects=event(&mut m,n,LoopEvent::NativeTool{turn:1,call:call("get_item","two",json!({"id":"fixture"}))});
        assert!(effects.iter().any(|e|matches!(e,LoopEffect::StopWorker)));
        assert!(m.terminal().is_none());event(&mut m,n,LoopEvent::StopAcknowledged{uncertain:false});
        assert_eq!(m.terminal().unwrap().reason,TerminalReason::BudgetExceeded);

        let (mut m,n)=machine(LoopProtocol::Native,&["get_item"],LoopPolicy::default());
        start(&mut m,n,StartOrigin::OwnerReviewed);
        let mut effects=event(&mut m,n,LoopEvent::NativeTool{turn:1,call:call("get_item","one",json!({"id":"fixture"}))});
        let LoopEffect::PermitNativeTool{permit,call}=effects.remove(0)else{panic!()};
        permit.claim_tool(&call).unwrap();
        let effects=provider(&mut m,n,1,"premature end".into());
        assert!(effects.iter().any(|e|matches!(e,LoopEffect::StopWorker)));
        assert!(!permit.guard_current()&&m.terminal().is_none());
        event(&mut m,n,LoopEvent::StopAcknowledged{uncertain:true});
        assert_eq!(m.terminal().unwrap().reason,TerminalReason::Interrupted);
    }
    #[test]
    fn duplicate_tool_and_embedded_markup_fail_closed(){
        let (mut m,n)=machine(LoopProtocol::Xml,&["get_item"],LoopPolicy::default());
        start(&mut m,n,StartOrigin::OwnerReviewed);
        provider(&mut m,n,1,"prose <tool_call name=\"get_item\" id=\"x\">".into());
        assert_eq!(m.terminal().unwrap().reason,TerminalReason::Failed);
        let (mut m,n)=machine(LoopProtocol::Xml,&["get_item"],LoopPolicy::default());
        start(&mut m,n,StartOrigin::OwnerReviewed);let review=xml_review(&mut m,n,1);let permit=execute(&mut m,n,review);let (ticket,wire)=xml_result(&mut m,n,&permit);
        let mut effects=event(&mut m,n,LoopEvent::DecideXmlDisclosure{ticket,approved:true,next_turn:2});
        let LoopEffect::DispatchProvider{permit,..}=effects.remove(0)else{panic!()};permit.claim_payload(wire.as_bytes()).unwrap();
        provider(&mut m,n,2,xml_call("call1","get_item",&json!({"id":"fixture"})));
        assert_eq!(m.terminal().unwrap().reason,TerminalReason::Denied);
    }
}
