//! Typed security observations from the trusted host. No raw content, path,
//! URL, credential, prompt, provider call ID or mutable authorization token.
use anyhow::{ensure,Result};
use serde::Serialize;
use std::{collections::BTreeMap,sync::{Arc,Mutex}};
use uuid::Uuid;

#[derive(Debug,Clone,Copy,PartialEq,Eq,PartialOrd,Ord,Serialize)]
#[serde(rename_all="snake_case")]
pub enum AlertCategory {
    SensitiveLocator,
    CredentialResult,
    NetworkRequested,
    ExternalOperation,
    DisclosureBoundaryUnavailable,
}

fn canonical_v4(id:&str)->bool{
    Uuid::parse_str(id).is_ok_and(|u|u.get_version_num()==4&&u.to_string()==id)
}

/// Only a host binding derived from an actual launched study attempt.
#[derive(Debug,Clone,PartialEq,Eq,Serialize)]
pub struct SecurityAlertScope {
    project_id:String,
    generation:u64,
    task_id:String,
    attempt_id:String,
}

impl SecurityAlertScope {
    pub fn new(project:&str,generation:u64,task:&str,attempt:&str)->Result<Self>{
        ensure!(generation>0 && [project,task,attempt].iter().all(|id|canonical_v4(id)),
            "Security observation scope unavailable");
        Ok(Self{project_id:project.into(),generation,task_id:task.into(),attempt_id:attempt.into()})
    }
    pub fn project_id(&self)->&str{&self.project_id}
    pub fn generation(&self)->u64{self.generation}
    pub fn task_id(&self)->&str{&self.task_id}
    pub fn attempt_id(&self)->&str{&self.attempt_id}
    pub fn from_task_attempt(binding:&crate::agent_loop::TaskAttemptBinding)->Result<Self>{
        Self::new(&binding.project_id,binding.project_revision,&binding.task_id,&binding.run_id)
    }
    pub fn from_transcript(scope:&crate::turn_transcript::TranscriptScope)->Result<Self>{
        scope.validate()?;
        match (&scope.project_id,scope.project_revision,&scope.task_id,&scope.task_attempt_id){
            (Some(p),Some(g),Some(t),Some(a))=>Self::new(p,g,t,a),
            _=>anyhow::bail!("Security observation scope unavailable"),
        }
    }
}

/// Event identity allocated by the host, never a model's call identifier.
/// There is deliberately no deserialization or generic data field.
#[derive(Debug,Clone,PartialEq,Eq,Serialize)]
pub struct SecurityAlertSignal{
    scope:SecurityAlertScope,
    event_id:String,
    category:AlertCategory,
}
impl SecurityAlertSignal{
    pub fn new(scope:SecurityAlertScope,event:Uuid,category:AlertCategory)->Result<Self>{
        ensure!(event.get_version_num()==4,"Security observation event unavailable");
        Ok(Self{scope,event_id:event.to_string(),category})
    }
    pub fn scope(&self)->&SecurityAlertScope{&self.scope}
    pub fn event_id(&self)->&str{&self.event_id}
    pub fn category(&self)->AlertCategory{self.category}
}

/// A one-way host reporting callback. The recipient cannot return an
/// authorization or cause a withheld operation to proceed.
#[derive(Clone)]
pub struct SecurityAlertChannel{
    scope:SecurityAlertScope,
    callback:Arc<dyn Fn(SecurityAlertSignal)+Send+Sync>,
    // Repeated nested/streamed checks without per-operation provenance are
    // coalesced as one attempt-level observation of each enum category.
    attempt_events:Arc<Mutex<BTreeMap<AlertCategory,Uuid>>>,
}
impl SecurityAlertChannel{
    pub fn new(scope:SecurityAlertScope,callback:impl Fn(SecurityAlertSignal)+Send+Sync+'static)->Self{
        Self{scope,callback:Arc::new(callback),attempt_events:Arc::new(Mutex::new(BTreeMap::new()))}
    }
    pub fn scope(&self)->&SecurityAlertScope{&self.scope}
    /// An actual host dispatch has its own operation nonce. All checks tied
    /// to that nonce deduplicate at the receiving ledger.
    pub fn report_operation(&self,host_event:Uuid,category:AlertCategory){
        if let Ok(signal)=SecurityAlertSignal::new(self.scope.clone(),host_event,category){
            // Reporting failure must never weaken the existing deny gate.
            let _=std::panic::catch_unwind(std::panic::AssertUnwindSafe(||(self.callback)(signal)));
        }
    }
    /// Used only for a genuinely observed attempt-level disclosure boundary,
    /// NOT claimed OS/network audit or a fabricated operation.
    pub fn report_attempt(&self,category:AlertCategory){
        let event=match self.attempt_events.lock(){
            Ok(mut map)=>*map.entry(category).or_insert_with(Uuid::new_v4),
            Err(_)=>return,
        };
        self.report_operation(event,category);
    }
}
