//! Owner-scoped local research attempt state. No filesystem, network, execution,
//! grants, task success transition, or model authority are available here.
use anyhow::{ensure,Result};
use litshop_plugins::{acp::native_research_denied,lifecycle_wire::{self,CompletionReport,LifecycleCall,OwnerAnswer,PhaseReport,QuestionRequest,TaskDescriptor}};
use serde::{Deserialize,Serialize};
use serde_json::{json,Value};
use std::{collections::BTreeSet,sync::{Arc,Mutex,atomic::{AtomicBool,Ordering}},time::{Duration,Instant}};

#[derive(Debug,Clone,PartialEq,Eq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LifecycleBinding{pub project:Option<String>,pub task:Option<String>,pub conversation:String,pub attempt:String}
impl LifecycleBinding{pub fn ordinary(conversation:String,project:Option<String>)->Self{Self{project,task:None,conversation,attempt:uuid::Uuid::new_v4().to_string()}}
pub(crate) fn valid(&self)->bool{
    let bounded=|s:&str|!s.is_empty()&&s.len()<=128&&s.bytes().all(|b|b.is_ascii_alphanumeric()||matches!(b,b'_'|b'-'));
    bounded(&self.conversation)&&bounded(&self.attempt)&&self.project.as_deref().is_none_or(bounded)&&self.task.as_deref().is_none_or(bounded)&&(self.task.is_none()||self.project.is_some())
}}
#[derive(Debug,Clone,PartialEq,Eq,Serialize,Deserialize)]
#[serde(tag="kind",rename_all="snake_case",deny_unknown_fields)]
pub enum LifecycleEvent { Descriptor{value:TaskDescriptor}, Phase{report:PhaseReport}, Question{review_id:String,request:QuestionRequest}, Answer{review_id:String,answer:OwnerAnswer}, QuestionDenied{review_id:String}, QuestionInterrupted{review_id:String}, Completion{report:CompletionReport} }
#[derive(Debug,Clone,PartialEq,Eq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LifecycleSnapshot{pub binding:LifecycleBinding,pub events:Vec<LifecycleEvent>,pub completion:Option<CompletionReport>,pub pending_question:Option<String>,pub revoked:bool}
/// This review is host-only; the owner result is returned to the same call.
#[derive(Clone,Debug)]
pub struct QuestionReview{pub binding:LifecycleBinding,pub review_id:String,pub request:QuestionRequest,pub deadline:Instant}
#[derive(Clone,Debug)]
pub struct SecretRequestReview{
    pub binding:LifecycleBinding,pub review_id:String,pub request:litshop_plugins::execution_secret_wire::Request,pub deadline:Instant,
}
type SecretReviewer=dyn Fn(SecretRequestReview,&dyn Fn()->bool)->Result<Option<litshop_plugins::execution_secret_wire::Receipt>>+Send+Sync;
type Reviewer=dyn Fn(QuestionReview,&dyn Fn()->bool)->Result<Option<OwnerAnswer>>+Send+Sync;
struct State{journal:Option<crate::lifecycle_archive::AttemptJournal>,binding:LifecycleBinding,archived:Vec<LifecycleSnapshot>,events:Vec<LifecycleEvent>,completion:Option<CompletionReport>,pending:Option<String>,last_phase:bool,secret_calls:u8}
struct Shared{descriptor_title:Option<Option<String>>,archive:Option<crate::lifecycle_archive::LifecycleArchive>,binding:LifecycleBinding,names:Vec<String>,definitions:Vec<Value>,revoked:AtomicBool,dispatch:Mutex<()>,state:Mutex<State>,review:Arc<Reviewer>,secret_review:Option<Arc<SecretReviewer>>}
#[derive(Clone)]
pub struct LifecycleLease(Arc<Shared>);
impl LifecycleLease{
    /// Caller must obtain explicit owner approval of this exact attempt/scope
    /// and name set before construction. The profile ceiling is independent.
    pub fn new(binding:LifecycleBinding,names:&BTreeSet<String>,reviewer:impl Fn(QuestionReview,&dyn Fn()->bool)->Result<Option<OwnerAnswer>>+Send+Sync+'static)->Result<Self>{
        Self::construct(binding,names,None,None,reviewer)
    }
    pub fn new_durable(binding:LifecycleBinding,names:&BTreeSet<String>,archive:crate::lifecycle_archive::LifecycleArchive,reviewer:impl Fn(QuestionReview,&dyn Fn()->bool)->Result<Option<OwnerAnswer>>+Send+Sync+'static)->Result<Self>{
        Self::construct(binding,names,Some(archive),None,reviewer)
    }
    /// Explicit reviewed scheduled-only descriptor: None means a new title;
    /// Some pins the permanent previously recorded title through retry.
    pub fn new_task_descriptor(binding:LifecycleBinding,names:&BTreeSet<String>,expected_title:Option<String>,reviewer:impl Fn(QuestionReview,&dyn Fn()->bool)->Result<Option<OwnerAnswer>>+Send+Sync+'static)->Result<Self>{
        if let Some(title)=&expected_title{TaskDescriptor{title:title.clone(),summary:"validation".into()}.validate()?;}
        Self::construct(binding,names,None,Some(expected_title),reviewer)
    }
    pub fn descriptor_title(&self)->Option<&Option<String>>{self.0.descriptor_title.as_ref()}
    fn construct(binding:LifecycleBinding,names:&BTreeSet<String>,archive:Option<crate::lifecycle_archive::LifecycleArchive>,descriptor_title:Option<Option<String>>,reviewer:impl Fn(QuestionReview,&dyn Fn()->bool)->Result<Option<OwnerAnswer>>+Send+Sync+'static)->Result<Self>{
        ensure!(binding.valid()&&!names.is_empty()&&names.iter().all(|n|lifecycle_wire::is_tool(n)),"invalid reviewed lifecycle binding or scope");
        ensure!(names.contains(lifecycle_wire::TASK_DESCRIPTOR)==descriptor_title.is_some()&&(descriptor_title.is_none()||binding.task.is_some()),"Task descriptor requires explicit scheduled attempt review");
        let definitions=names.iter().map(|n|lifecycle_wire::definition(n).expect("known tool")).collect();
        let journal=archive.as_ref().map(|a|a.begin(binding.clone())).transpose()?;
        Ok(Self(Arc::new(Shared{descriptor_title,archive,binding:binding.clone(),names:names.iter().cloned().collect(),definitions,revoked:AtomicBool::new(false),dispatch:Mutex::new(()),state:Mutex::new(State{journal,binding,archived:Vec::new(),events:Vec::new(),completion:None,pending:None,last_phase:false,secret_calls:0}),review:Arc::new(reviewer),secret_review:None})))
    }
    /// Attach the owner-only modal callback to an already selected project
    /// attempt before sharing the lease. Requesting or storing a secret is
    /// never an execution or network authorization.
    pub fn with_secret_requests(mut self,reviewer:impl Fn(SecretRequestReview,&dyn Fn()->bool)->Result<Option<litshop_plugins::execution_secret_wire::Receipt>>+Send+Sync+'static)->Result<Self>{
        let shared=Arc::get_mut(&mut self.0).ok_or_else(native_research_denied)?;
        ensure!(shared.binding.project.is_some()&&shared.secret_review.is_none(),"Project-scoped secret request unavailable");
        shared.secret_review=Some(Arc::new(reviewer));
        shared.names.push(litshop_plugins::execution_secret_wire::TOOL.into());shared.names.sort();
        shared.definitions.push(litshop_plugins::execution_secret_wire::definition());
        shared.definitions.sort_by(|a,b|a["name"].as_str().cmp(&b["name"].as_str()));
        Ok(self)
    }
    pub fn binding(&self)->&LifecycleBinding{&self.0.binding}
    pub fn current_binding(&self)->Result<LifecycleBinding>{Ok(self.0.state.lock().map_err(|_|native_research_denied())?.binding.clone())}
    pub fn tool_names(&self)->&[String]{&self.0.names}
    pub fn tool_definitions(&self)->&[Value]{&self.0.definitions}
    pub fn is_live(&self)->bool{!self.0.revoked.load(Ordering::Acquire)}
    pub(crate) fn try_dispatch(&self)->Result<std::sync::MutexGuard<'_,()>>{self.0.dispatch.try_lock().map_err(|_|native_research_denied())}
    pub(crate) fn may_dispatch(&self)->bool{self.0.state.lock().map(|s|s.completion.is_none()&&s.pending.is_none()).unwrap_or(false)}
    pub fn is_terminal(&self)->bool{self.0.state.lock().map(|s|s.completion.is_some()).unwrap_or(true)}
    pub fn revoke(&self){self.0.revoked.store(true,Ordering::Release);}
    fn snapshot_state(&self,s:&State)->LifecycleSnapshot{LifecycleSnapshot{binding:s.binding.clone(),events:s.events.clone(),completion:s.completion.clone(),pending_question:s.pending.clone(),revoked:!self.is_live()}}
    fn persist(&self,s:&mut State)->Result<()>{if s.journal.is_some(){let next=self.snapshot_state(s);if let Err(e)=s.journal.as_mut().unwrap().persist(next){self.revoke();return Err(e);}}Ok(())}
    pub fn snapshot(&self)->Result<LifecycleSnapshot>{let s=self.0.state.lock().map_err(|_|native_research_denied())?;Ok(self.snapshot_state(&s))}
    pub fn archived_attempts(&self)->Result<Vec<LifecycleSnapshot>>{Ok(self.0.state.lock().map_err(|_|native_research_denied())?.archived.clone())}
    /// Only an explicit owner-hosted ordinary conversation may renew a normally
    /// completed attempt. Scheduler task bindings are not reusable.
    pub fn renew_ordinary_attempt(&self)->Result<()>{self.renew_attempt(uuid::Uuid::new_v4().to_string())}
    pub fn renew_attempt(&self,new_attempt:String)->Result<()> {
        let _dispatch=self.try_dispatch()?;let mut s=self.0.state.lock().map_err(|_|native_research_denied())?;
        let mut next=s.binding.clone();next.attempt=new_attempt;
        ensure!(self.is_live()&&s.binding.task.is_none()&&s.completion.is_some()&&s.pending.is_none()&&next.valid()&&next!=s.binding&&s.archived.len()<128&&!s.archived.iter().any(|a|a.binding==next),"attempt renewal denied");
        let journal=self.0.archive.as_ref().map(|a|a.begin(next.clone())).transpose()?;
        let snapshot=LifecycleSnapshot{binding:s.binding.clone(),events:std::mem::take(&mut s.events),completion:s.completion.take(),pending_question:None,revoked:false};s.archived.push(snapshot);s.binding=next;s.journal=journal;s.last_phase=false;s.secret_calls=0;Ok(())
    }
    /// Interrupted question remains pending for local owner review/recovery.
    /// Resolve exact retained request, without sending anything to a stale peer.
    pub fn resolve_interrupted_question(&self,id:&str,answer:Option<OwnerAnswer>)->Result<()> {
        let _dispatch=self.try_dispatch()?;let mut s=self.0.state.lock().map_err(|_|native_research_denied())?;
        ensure!(s.pending.as_deref()==Some(id)&&matches!(s.events.last(),Some(LifecycleEvent::QuestionInterrupted{review_id}) if review_id==id),"no matching interrupted question");
        let request=s.events.iter().rev().find_map(|e|if let LifecycleEvent::Question{review_id,request}=e{(review_id==id).then_some(request)}else{None}).ok_or_else(native_research_denied)?;
        if let Some(a)=answer{a.validate(request)?;s.events.push(LifecycleEvent::Answer{review_id:id.into(),answer:a});}else{s.events.push(LifecycleEvent::QuestionDenied{review_id:id.into()});}s.pending=None;self.persist(&mut s)?;Ok(())
    }
    pub(crate) fn note_activity(&self){if let Ok(mut s)=self.0.state.lock(){if s.completion.is_none()&&s.pending.is_none(){s.last_phase=false;}}}
    pub fn call(&self,name:&str,args:&Value,current:&dyn Fn()->bool)->Result<Value>{
        let live=||self.is_live()&&current();
        if !live()||!self.tool_names().iter().any(|n|n==name){return Err(native_research_denied());}
        if name==litshop_plugins::execution_secret_wire::TOOL{
            let review=self.0.secret_review.as_ref().ok_or_else(native_research_denied)?;
            let request=litshop_plugins::execution_secret_wire::parse(args).map_err(|_|native_research_denied())?;
            let mut state=self.0.state.lock().map_err(|_|native_research_denied())?;
            ensure!(live()&&state.binding.project.is_some()&&state.completion.is_none()&&state.pending.is_none()&&state.secret_calls<4,"Secret request unavailable");
            state.secret_calls+=1;
            let binding=state.binding.clone();
            drop(state);
            let deadline=Instant::now()+Duration::from_secs(120);
            let current=||live()&&Instant::now()<deadline;
            let context=SecretRequestReview{binding,review_id:uuid::Uuid::new_v4().to_string(),request:request.clone(),deadline};
            let answer=review(context,&current).map_err(|_|native_research_denied())?;
            ensure!(current(),"Secret request expired");
            return match answer{
                Some(receipt)=>{receipt.validate(&request).map_err(|_|native_research_denied())?;Ok(serde_json::to_value(receipt)?)}
                None=>Ok(json!({"status":"cancelled","available":false})),
            };
        }
        let call=lifecycle_wire::parse(name,args).map_err(|_|native_research_denied())?;
        let mut state=self.0.state.lock().map_err(|_|native_research_denied())?;
        if !live()||state.completion.is_some()||state.pending.is_some()||state.events.len()>=128{return Err(native_research_denied());}
        match call{
            LifecycleCall::Descriptor(value)=>{
                if state.binding.task.is_none()||!self.0.descriptor_title.as_ref().is_some_and(|t|t.as_ref().is_none_or(|title|title==&value.title))||state.events.iter().any(|e|matches!(e,LifecycleEvent::Descriptor{..})){return Err(native_research_denied());}
                state.events.push(LifecycleEvent::Descriptor{value});self.persist(&mut state)?;
                Ok(json!({"descriptor_recorded":true,"published":false}))
            }
            LifecycleCall::Complete(report)=>{
                if state.binding.task.is_none()&&report.checklist.is_empty(){return Err(native_research_denied());}
                state.events.push(LifecycleEvent::Completion{report:report.clone()});state.completion=Some(report);self.persist(&mut state)?;
                Ok(json!({"report_recorded":true,"terminal":true,"success_verified":false}))
            }
            LifecycleCall::Phase(report)=>{
                if state.last_phase||state.events.iter().any(|e|matches!(e,LifecycleEvent::Phase{report:r} if r==&report)){return Err(native_research_denied());}
                state.last_phase=true;state.events.push(LifecycleEvent::Phase{report});self.persist(&mut state)?;Ok(json!({"phase_recorded":true,"terminal":false}))
            }
            LifecycleCall::Ask(request)=>{
                if state.events.len()>125||state.events.iter().any(|e|matches!(e,LifecycleEvent::Question{request:r,..} if r==&request)){return Err(native_research_denied());}
                let review_id=uuid::Uuid::new_v4().to_string();let deadline=Instant::now()+Duration::from_secs(120);
                let binding=state.binding.clone();state.pending=Some(review_id.clone());state.events.push(LifecycleEvent::Question{review_id:review_id.clone(),request:request.clone()});self.persist(&mut state)?;drop(state);
                // The callback must observe the supplied guard and deadline;
                // no controller/authority lock is held while the owner thinks.
                let current_question=||live()&&Instant::now()<deadline;
                let answer=(self.0.review)(QuestionReview{binding,review_id:review_id.clone(),request:request.clone(),deadline},&current_question);
                let mut state=self.0.state.lock().map_err(|_|native_research_denied())?;
                if state.pending.as_deref()!=Some(review_id.as_str()){return Err(native_research_denied());}
                state.last_phase=false;
                match answer{
                    Ok(Some(answer)) if current_question()&&answer.validate(&request).is_ok()=>{state.pending=None;state.events.push(LifecycleEvent::Answer{review_id,answer:answer.clone()});self.persist(&mut state)?;Ok(json!({"owner_answer":answer,"grants_permission":false,"data_is_untrusted":true}))},
                    Ok(None) if current_question()=>{state.pending=None;state.events.push(LifecycleEvent::QuestionDenied{review_id});self.persist(&mut state)?;Err(native_research_denied())},
                    _=>{state.events.push(LifecycleEvent::QuestionInterrupted{review_id});self.persist(&mut state)?;Err(native_research_denied())},
                }
            }
        }
    }
}
#[cfg(test)]mod tests{use super::*;#[test]fn exact_attempt_and_terminal(){
    let names=lifecycle_wire::TOOLS.iter().map(|s|s.to_string()).collect();let binding=LifecycleBinding{project:Some("project".into()),task:Some("task".into()),conversation:"conversation".into(),attempt:"attempt".into()};
    let lease=LifecycleLease::new(binding.clone(),&names,|r,c|{assert!(c());assert_eq!(r.request.options.len(),2);Ok(Some(OwnerAnswer::Option{id:"a".into()}))}).unwrap();
    let phase=json!({"phase":"read","report":"read A"});assert!(lease.call("phase_report",&phase,&||true).is_ok());assert!(lease.call("phase_report",&json!({"phase":"next","report":"spam"}),&||true).is_err());
    let q=json!({"question":"choose","options":[{"id":"a","label":"A"},{"id":"b","label":"B"}]});assert!(lease.call("ask_question",&q,&||true).is_ok());assert!(lease.call("ask_question",&q,&||true).is_err());
    let report=json!({"outcome":"blocked","report":"blocked","checklist":[{"item":"check","done":false}],"dependencies":[]});assert!(lease.call("complete",&report,&||true).is_ok());assert!(lease.is_terminal());assert!(lease.call("complete",&report,&||true).is_err());let s=lease.snapshot().unwrap();assert_eq!(s.binding,binding);assert!(!s.completion.unwrap().claimed_ready());
}
#[test]fn secret_request_is_private_scoped_bounded_and_metadata_only(){
    use litshop_plugins::execution_secret_wire::{TOOL,Receipt};
    let names=BTreeSet::from(["phase_report".into()]);
    let project=uuid::Uuid::new_v4().to_string();let binding=LifecycleBinding::ordinary("chat".into(),Some(project));
    let count=Arc::new(std::sync::atomic::AtomicUsize::new(0));let observed=count.clone();let expected=binding.clone();
    let lease=LifecycleLease::new(binding,&names,|_,_|Ok(None)).unwrap().with_secret_requests(move|r,current|{
        assert!(current());assert_eq!(r.binding,expected);let count=observed.fetch_add(1,Ordering::AcqRel);
        if count==1{return Ok(None)}
        Ok(Some(Receipt{alias:format!("secret:{}",uuid::Uuid::new_v4()),name:r.request.name,purpose:r.request.purpose,variable:r.request.variable,status:"available".into(),available:true}))
    }).unwrap();
    let args=json!({"name":"Fixture service","purpose":"Read papers","variable":"FIXTURE_API_KEY"});
    let mut wrong=args.clone();wrong["value"]=json!("raw not permitted");
    assert!(lease.call(TOOL,&wrong,&||true).is_err());assert_eq!(count.load(Ordering::Acquire),0);
    let receipt=lease.call(TOOL,&args,&||true).unwrap();assert!(receipt["alias"].as_str().unwrap().starts_with("secret:"));assert!(receipt.get("value").is_none());
    assert_eq!(lease.call(TOOL,&args,&||true).unwrap()["status"],"cancelled");
    for _ in 0..2{assert!(lease.call(TOOL,&args,&||true).is_ok())}
    assert!(lease.call(TOOL,&args,&||true).is_err());assert!(lease.snapshot().unwrap().events.is_empty());
    lease.revoke();assert!(lease.call(TOOL,&args,&||true).is_err());
}
}
