//! Scoped security observations and independent reviewer adjudication.
//! An alert is a local host report, never a permission grant or a promise
//! that arbitrary native code was sandboxed.
use anyhow::{ensure,Result};
pub use litshop_plugins::execution_security_signal::{AlertCategory,SecurityAlertScope,SecurityAlertSignal,SecurityAlertChannel};
use crate::reviewer_policy::{Gate,ReviewSubject,Verdict,project_gate::{self,TaskScope,DecisionPeer,LiveReview,Denial}};
use serde::Serialize;
use std::{collections::BTreeMap,sync::{Arc,Mutex},time::Duration};

pub const MAX_ALERTS_PER_ATTEMPT:usize=128;

#[derive(Debug,Clone,Copy,PartialEq,Eq,Serialize)]
#[serde(rename_all="snake_case",tag="state",content="verdict")]
pub enum AlertDisposition {
    /// Blocked until separately adjudicated; no operation can resume merely
    /// because an alert was recorded.
    HeldPending,
    HeldReviewerUnavailable,
    HeldStaleOrRevoked,
    HeldInvalid,
    /// The reviewer considered the observation. Even an Approve here does
    /// not authorize a sensitive read, external connection or program run.
    ReviewedNoGrant(Verdict),
}

#[derive(Debug,Clone,PartialEq,Eq,Serialize)]
pub struct SecurityAlert{
    pub observation:SecurityAlertSignal,
    pub count:u32,
    pub disposition:AlertDisposition,
}
#[derive(Debug,Clone,PartialEq,Eq,Serialize)]
pub struct SecurityAlertReceipt{
    pub scope:SecurityAlertScope,
    pub alerts:Vec<SecurityAlert>,
    /// A saturated ledger is not permission to ignore future denials.
    pub saturated:bool,
}

struct Entry{
    record:SecurityAlert,
    adjudication_started:bool,
}
#[derive(Default)]
struct LedgerState{
    entries:BTreeMap<(String,AlertCategory),Entry>,
    saturated:bool,
    retired:bool,
}
/// Bounded for one live task attempt. Scheduler recovery never replays an
/// interrupted attempt; a later run must obtain a new scope and ledger.
pub struct SecurityAlertLedger{
    scope:SecurityAlertScope,
    state:Mutex<LedgerState>,
}
impl SecurityAlertLedger{
    pub fn new(scope:SecurityAlertScope)->Arc<Self>{
        Arc::new(Self{scope,state:Mutex::new(LedgerState::default())})
    }
    pub fn scope(&self)->&SecurityAlertScope{&self.scope}
    /// Production with no independently attested reviewer must explicitly use
    /// the unavailable channel. A configured role alone is not availability.
    pub fn channel(self:&Arc<Self>,isolated_reviewer_available:bool)->SecurityAlertChannel{
        let weak=Arc::downgrade(self);
        SecurityAlertChannel::new(self.scope.clone(),move|signal|{
            if let Some(ledger)=weak.upgrade(){
                let _=ledger.observe(signal,isolated_reviewer_available);
            }
        })
    }
    /// No model inputs. A replay increments only a bounded occurrence count,
    /// not the number of reviewer requests or authority.
    pub fn observe(&self,signal:SecurityAlertSignal,isolated_reviewer_available:bool)->Result<()>{
        ensure!(signal.scope()==&self.scope,"Security observation scope differs");
        let mut state=self.state.lock().map_err(|_|anyhow::anyhow!("Security alert ledger unavailable"))?;
        ensure!(!state.retired,"Security alert attempt retired");
        let key=(signal.event_id().to_owned(),signal.category());
        if let Some(entry)=state.entries.get_mut(&key){
            entry.record.count=entry.record.count.saturating_add(1);
            return Ok(());
        }
        if state.entries.len()>=MAX_ALERTS_PER_ATTEMPT{
            state.saturated=true;
            anyhow::bail!("Security alert ledger saturated");
        }
        state.entries.insert(key,Entry{record:SecurityAlert{observation:signal,count:1,
            disposition:if isolated_reviewer_available{AlertDisposition::HeldPending}else{AlertDisposition::HeldReviewerUnavailable}},
            adjudication_started:!isolated_reviewer_available});
        Ok(())
    }
    pub fn receipt(&self)->Result<SecurityAlertReceipt>{
        let state=self.state.lock().map_err(|_|anyhow::anyhow!("Security alert ledger unavailable"))?;
        Ok(SecurityAlertReceipt{scope:self.scope.clone(),alerts:state.entries.values().map(|e|e.record.clone()).collect(),saturated:state.saturated})
    }
    pub fn retire(&self){
        if let Ok(mut state)=self.state.lock(){
            state.retired=true;
            for entry in state.entries.values_mut(){
                if entry.record.disposition==AlertDisposition::HeldPending{
                    entry.record.disposition=AlertDisposition::HeldStaleOrRevoked;
                }
            }
        }
    }

    /// Consume a real pending observation once. No raw arguments/response
    /// reasons are retained or returned. A stale scope, reviewer, underlying
    /// operation or isolation attestation cannot produce a reviewed verdict.
    /// A separate authorization path is still required for every effect.
    pub fn adjudicate(
        &self,event_id:&str,category:AlertCategory,task_scope:&TaskScope,peer:Option<&mut dyn DecisionPeer>,
        fresh:impl Fn(&ReviewSubject)->Result<LiveReview>,
        gate:impl Fn(&ReviewSubject)->Gate,
        lifetime:Duration,
    )->Result<AlertDisposition>{
        let key=(event_id.to_owned(),category);
        let signal={
            let mut state=self.state.lock().map_err(|_|anyhow::anyhow!("Security alert ledger unavailable"))?;
            ensure!(!state.retired,"Security alert attempt retired");
            let entry=state.entries.get_mut(&key).ok_or_else(||anyhow::anyhow!("Security alert unavailable"))?;
            ensure!(!entry.adjudication_started,"Security alert already adjudicated or unavailable");
            entry.adjudication_started=true;
            entry.record.observation.clone()
        };
        let answer=project_gate::assess_security_alert(task_scope,&signal,peer,fresh,gate,lifetime);
        let disposition=match answer{
            Ok(verdict)=>AlertDisposition::ReviewedNoGrant(verdict),
            Err(Denial::Unavailable)=>AlertDisposition::HeldReviewerUnavailable,
            Err(Denial::Stale|Denial::OutsideScope)=>AlertDisposition::HeldStaleOrRevoked,
            Err(_)=>AlertDisposition::HeldInvalid,
        };
        let mut state=self.state.lock().map_err(|_|anyhow::anyhow!("Security alert ledger unavailable"))?;
        let retired=state.retired;
        let entry=state.entries.get_mut(&key).ok_or_else(||anyhow::anyhow!("Security alert unavailable"))?;
        entry.record.disposition=if retired{AlertDisposition::HeldStaleOrRevoked}else{disposition};
        Ok(entry.record.disposition)
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    use uuid::Uuid;

    fn scope()->SecurityAlertScope{
        SecurityAlertScope::new(&Uuid::new_v4().to_string(),1,&Uuid::new_v4().to_string(),&Uuid::new_v4().to_string()).unwrap()
    }
    #[test]
    fn scoped_bounded_replay_dedup_never_invents_review_or_authority()->Result<()>{
        let own=scope();
        let other=scope();
        let ledger=SecurityAlertLedger::new(own.clone());
        let channel=ledger.channel(false);
        let id=Uuid::new_v4();
        channel.report_operation(id,AlertCategory::SensitiveLocator);
        channel.report_operation(id,AlertCategory::SensitiveLocator);
        channel.report_attempt(AlertCategory::CredentialResult);
        channel.clone().report_attempt(AlertCategory::CredentialResult);
        let receipt=ledger.receipt()?;
        assert_eq!(receipt.alerts.len(),2);
        assert!(receipt.alerts.iter().all(|a|a.count==2&&a.disposition==AlertDisposition::HeldReviewerUnavailable));
        let json=serde_json::to_value(receipt)?;
        let observation=json["alerts"][0]["observation"].as_object().unwrap();
        assert_eq!(observation.keys().cloned().collect::<std::collections::BTreeSet<_>>(),
            ["scope","event_id","category"].iter().map(|k|k.to_string()).collect());
        assert!(ledger.observe(SecurityAlertSignal::new(other,id,AlertCategory::SensitiveLocator)?,true).is_err());
        for _ in 2..MAX_ALERTS_PER_ATTEMPT{
            channel.report_operation(Uuid::new_v4(),AlertCategory::ExternalOperation);
        }
        assert!(ledger.observe(SecurityAlertSignal::new(own.clone(),Uuid::new_v4(),AlertCategory::NetworkRequested)?,true).is_err());
        assert_eq!(ledger.receipt()?.alerts.len(),MAX_ALERTS_PER_ATTEMPT);
        assert!(ledger.receipt()?.saturated);
        ledger.retire();
        assert!(ledger.observe(SecurityAlertSignal::new(own,id,AlertCategory::SensitiveLocator)?,true).is_err());
        Ok(())
    }
}
