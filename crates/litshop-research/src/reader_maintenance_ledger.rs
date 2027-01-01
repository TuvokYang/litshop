//! Host-only exact maintenance intent and cumulative budget ledger.
//! A typed journal port must commit before any physical admission. No
//! provider invocation, timer, ordinary prompt admission or cache operation
//! is implemented here. Records are evidence, not bearer permissions.
use anyhow::{bail,ensure,Context,Result};
use litshop_plugins::agent_settings_projection::reader_maintenance::{self,Input,Plan,Quote,ReaderRole};
use serde::{Deserialize,Serialize};
use sha2::{Digest,Sha256};
use std::collections::BTreeMap;
use uuid::Uuid;

pub type Hash=[u8;32];
pub type Amount=u128; // currency × 10^12
const MAX_RECORDS:usize=4096;
const MAX_MAINTENANCE_CALLS:usize=128;
const MAX_APPROVAL_MS:u64=120_000;
const MIN_CALL_GAP_MS:u64=60_000;
fn hash(bytes:&[u8])->Hash{Sha256::digest(bytes).into()}
fn valid_hash(v:Hash)->bool{v!=[0;32]}

#[derive(Clone,Copy,Debug,Eq,PartialEq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LogicalReader{
    pub conversation:Uuid,pub library_identity:Hash,pub source_selection:Hash,
}
impl LogicalReader{
    pub(crate) fn validate(self)->Result<()>{
        ensure!(!self.conversation.is_nil()&&valid_hash(self.library_identity)&&valid_hash(self.source_selection),"Invalid logical reader witness");Ok(())
    }
}
#[derive(Clone,Copy,Debug,Eq,PartialEq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReaderActor{
    pub logical:LogicalReader,pub actor:Uuid,pub epoch:[u8;16],
    pub config_revision:u64,pub accepted_configuration:Hash,pub retained_prefix:Hash,
}
impl ReaderActor{
    pub(crate) fn validate(self)->Result<()>{
        self.logical.validate()?;
        ensure!(!self.actor.is_nil()&&self.epoch!=[0;16]&&self.config_revision>0&&valid_hash(self.accepted_configuration)&&valid_hash(self.retained_prefix),"Invalid exact reader actor witness");Ok(())
    }
}
#[derive(Clone,Copy,Debug,Eq,PartialEq,Serialize,Deserialize)]
pub enum Currency{Usd,Cny}
impl Currency{pub fn as_str(self)->&'static str{match self{Self::Usd=>"USD",Self::Cny=>"CNY"}}}
#[derive(Clone,Copy,Debug,Eq,PartialEq,Serialize,Deserialize)]
pub enum PaidAction{Refresh,Compact}
#[derive(Clone,Copy,Debug,Eq,PartialEq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BudgetSpec{
    pub logical:LogicalReader,pub currency:Currency,pub cap:Amount,
    /// Known exact total sunk/uncertain spend before opening this ledger.
    /// None means unknown; it never becomes an authorized zero balance.
    pub known_prior:Option<Amount>,
}
#[derive(Clone,Copy,Debug,Eq,PartialEq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExactIntent{
    pub call:Uuid,pub actor:ReaderActor,pub action:PaidAction,
    pub price_version:u64,pub tariff_witness:Hash,pub plan_witness:Hash,
    pub upper:Amount,pub scheduled_ms:u64,pub expires_exclusive_ms:u64,
}
impl ExactIntent{
    fn validate(self)->Result<()>{
        self.actor.validate()?;
        ensure!(!self.call.is_nil()&&self.price_version>0&&valid_hash(self.tariff_witness)&&valid_hash(self.plan_witness)
            &&self.scheduled_ms>0&&self.expires_exclusive_ms>self.scheduled_ms
            &&self.expires_exclusive_ms-self.scheduled_ms<=MAX_APPROVAL_MS,"Invalid exact maintenance intent");Ok(())
    }
}
#[derive(Clone,Copy,Debug,Eq,PartialEq,Serialize,Deserialize)]
#[serde(tag="kind",rename_all="snake_case",deny_unknown_fields)]
pub enum Settlement{
    /// Actual separately verified provider meter/charge receipt.
    Known{amount:Amount,usage_receipt:Hash},
    /// Admission happened but physical write/response/usage is uncertain.
    /// Charge the entire reservation, never automatically retry.
    Uncertain,
}
#[derive(Clone,Copy,Debug,Eq,PartialEq,Serialize,Deserialize)]
#[serde(tag="kind",rename_all="snake_case",deny_unknown_fields)]
pub enum Event{
    Open{budget:BudgetSpec},
    Reserve{intent:ExactIntent},
    Admit{call:Uuid,actor:ReaderActor,at_ms:u64},
    ReleaseBeforeAdmit{call:Uuid,actor:ReaderActor},
    Settle{call:Uuid,actor:ReaderActor,result:Settlement},
    /// Actual ordinary user turn consumption also belongs to the cumulative
    /// session ledger. Unknown bill blocks paid maintenance; it is not zero.
    UserTurn{turn_receipt:Hash,actor:ReaderActor,amount:Option<Amount>},
}
#[derive(Clone,Debug,Eq,PartialEq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Record{
    pub sequence:u64,pub previous:Hash,pub event:Event,pub digest:Hash,
}
impl Record{
    pub(crate) fn create(sequence:u64,previous:Hash,event:Event)->Result<Self>{
        ensure!(sequence>0&&sequence<=MAX_RECORDS as u64,"Maintenance ledger record bound");
        let digest=hash(&serde_json::to_vec(&("litshop-reader-maintenance-v1",sequence,previous,event))?);
        Ok(Self{sequence,previous,event,digest})
    }
}
/// Trusted host journal implementation must implement an exclusive,
/// durable append CAS (or report definite no-change/uncertain). Committed
/// acknowledges these exact bytes/head, not a later log or partial write.
/// No database/filesystem implementation is activated by this module.
pub enum AppendOutcome{Committed(Hash),Rejected,Unknown}
pub trait OwnedJournal{
    fn load(&mut self)->Result<Vec<Record>>;
    fn append(&mut self,expected:Hash,record:&Record)->AppendOutcome;
}
#[derive(Clone,Copy,Debug,Eq,PartialEq)]
enum State{Reserved,Admitted,Released,Settled}
#[derive(Clone,Copy,Debug)]
struct Row{intent:ExactIntent,state:State}
#[derive(Clone,Debug)]
struct Projection{
    budget:Option<BudgetSpec>,rows:BTreeMap<Uuid,Row>,user_turns:BTreeMap<Hash,Option<Amount>>,
    spent:Amount,held:Amount,blocked:bool,admitted_count:usize,last_admitted_ms:Option<u64>,head:Hash,sequence:u64,
}
impl Default for Projection{
    fn default()->Self{Self{budget:None,rows:BTreeMap::new(),user_turns:BTreeMap::new(),spent:0,held:0,blocked:false,
        admitted_count:0,last_admitted_ms:None,head:[0;32],sequence:0}}
}
impl Projection{
    fn total(&self)->Result<Amount>{self.spent.checked_add(self.held).context("Maintenance cumulative amount overflow")}
    fn budget(&self)->Result<BudgetSpec>{self.budget.context("Maintenance ledger not opened")}
    fn row(&self,call:Uuid,actor:ReaderActor,state:State)->Result<Row>{
        let r=*self.rows.get(&call).context("Unknown maintenance call")?;
        ensure!(r.intent.actor==actor&&r.state==state,"Stale or consumed maintenance event");Ok(r)
    }
    fn needed_terminal_slots(&self)->usize{
        self.rows.values().map(|r|match r.state{State::Reserved=>2,State::Admitted=>1,_=>0}).sum()
    }
    fn apply(&mut self,record:&Record)->Result<()>{
        let sequence=self.sequence.checked_add(1).context("Maintenance sequence overflow")?;
        ensure!(*record==Record::create(sequence,self.head,record.event)?,"Invalid maintenance journal chain");
        match record.event{
            Event::Open{budget}=>{
                ensure!(self.budget.is_none()&&self.sequence==0,"Duplicate maintenance budget");
                budget.logical.validate()?;
                self.spent=budget.known_prior.unwrap_or_default();
                self.blocked=budget.known_prior.is_none()||self.spent>budget.cap;
                self.budget=Some(budget);
            }
            Event::Reserve{intent}=>{
                intent.validate()?;let budget=self.budget()?;
                ensure!(intent.actor.logical==budget.logical&&!self.blocked&&self.rows.len()<MAX_MAINTENANCE_CALLS
                    &&!self.rows.contains_key(&intent.call)&&!self.rows.values().any(|r|matches!(r.state,State::Reserved|State::Admitted)),
                    "Maintenance cannot reserve another call");
                ensure!(self.last_admitted_ms.is_none_or(|last|intent.scheduled_ms.checked_sub(last).is_some_and(|n|n>=MIN_CALL_GAP_MS)),"Maintenance cadence limit");
                let held=self.held.checked_add(intent.upper).context("Maintenance reservation overflow")?;
                ensure!(self.spent.checked_add(held).is_some_and(|n|n<=budget.cap),"Session maintenance budget exceeded");
                self.held=held;self.rows.insert(intent.call,Row{intent,state:State::Reserved});
            }
            Event::Admit{call,actor,at_ms}=>{
                let r=self.row(call,actor,State::Reserved)?;
                ensure!(!self.blocked&&self.total()?<=self.budget()?.cap&&at_ms>=r.intent.scheduled_ms&&at_ms<r.intent.expires_exclusive_ms
                    &&self.last_admitted_ms.is_none_or(|last|at_ms.checked_sub(last).is_some_and(|n|n>=MIN_CALL_GAP_MS)),"Maintenance admission expired or blocked");
                self.admitted_count+=1;self.last_admitted_ms=Some(at_ms);self.rows.get_mut(&call).unwrap().state=State::Admitted;
            }
            Event::ReleaseBeforeAdmit{call,actor}=>{
                let r=self.row(call,actor,State::Reserved)?;
                self.held=self.held.checked_sub(r.intent.upper).context("Maintenance hold mismatch")?;self.rows.get_mut(&call).unwrap().state=State::Released;
            }
            Event::Settle{call,actor,result}=>{
                let r=self.row(call,actor,State::Admitted)?;
                let amount=match result{
                    Settlement::Known{amount,usage_receipt}=>{ensure!(valid_hash(usage_receipt),"Missing actual usage receipt");amount},
                    Settlement::Uncertain=>{self.blocked=true;r.intent.upper},
                };
                if amount>r.intent.upper{self.blocked=true;}
                self.held=self.held.checked_sub(r.intent.upper).context("Maintenance hold mismatch")?;
                self.spent=self.spent.checked_add(amount).context("Maintenance settled amount overflow")?;
                if self.total()?>self.budget()?.cap{self.blocked=true;}
                self.rows.get_mut(&call).unwrap().state=State::Settled;
            }
            Event::UserTurn{turn_receipt,actor,amount}=>{
                actor.validate()?;ensure!(actor.logical==self.budget()?.logical&&valid_hash(turn_receipt)&&!self.user_turns.contains_key(&turn_receipt),"Duplicate or foreign actual user turn");
                if let Some(amount)=amount{self.spent=self.spent.checked_add(amount).context("Maintenance user-turn amount overflow")?;}else{self.blocked=true;}
                if self.total()?>self.budget()?.cap{self.blocked=true;}
                self.user_turns.insert(turn_receipt,amount);
            }
        }
        // Reserve space for settling every held/admitted operation before
        // admitting another journal event.
        ensure!(sequence as usize+self.needed_terminal_slots()<=MAX_RECORDS,"Maintenance journal terminal space exhausted");
        self.sequence=record.sequence;self.head=record.digest;Ok(())
    }
}
#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub struct BudgetView{
    pub logical:LogicalReader,pub currency:Currency,pub cap:Amount,pub spent:Amount,pub reserved:Amount,
    pub calls_remaining:u8,pub blocked:bool,pub unresolved:bool,pub head:Hash,
}
/// Storage adapter independently validates the complete bounded legal chain,
/// including the supplied next event, before a database append. A hash-valid
/// but illegal transition must not survive just because it bypassed Ledger.
pub(crate) fn validate_storage_chain(logical:LogicalReader,records:&[Record],next:Option<&Record>)->Result<()>{
    logical.validate()?;ensure!(records.len()<=MAX_RECORDS,"Maintenance journal record limit");
    let mut p=Projection::default();
    for record in records{p.apply(record)?;}
    if let Some(next)=next{p.apply(next)?;}
    if let Some(budget)=p.budget{ensure!(budget.logical==logical,"Maintenance journal logical scope differs");}
    Ok(())
}
/// Local reviewed plan, reservation and dispatch witnesses are move-only,
/// not serialized, not reconstructed from a persisted journal, not a
/// provider permission. The future driver must enforce its own reviewed
/// action and real wire-admission checks.
pub struct MaintenanceReview{owner:Uuid,head:Hash,intent:ExactIntent}
pub struct ReservedCall{owner:Uuid,intent:ExactIntent}
pub struct AdmittedCall{owner:Uuid,intent:ExactIntent}
/// Nonserializable proof of a CURRENT exact journal reservation/settlement.
/// A mutable public display balance is not an authorization or receipt.
pub struct ReservationWitness{intent:ExactIntent}
pub struct SettlementWitness{intent:ExactIntent}
impl ReservationWitness{pub(crate) fn intent(&self)->ExactIntent{self.intent}}
impl SettlementWitness{pub(crate) fn intent(&self)->ExactIntent{self.intent}}
impl MaintenanceReview{pub fn intent(&self)->ExactIntent{self.intent}}
impl ReservedCall{pub fn intent(&self)->ExactIntent{self.intent}}
impl AdmittedCall{pub fn intent(&self)->ExactIntent{self.intent}}
/// Exact fresh actual route/source/config/tariff/cost proof supplied by
/// the reviewed native writer. A matching receipt only reserves accounting;
/// no generic send, cache-control or provider authorization exists here.
pub struct WriterAdmission{
    pub actor:ReaderActor,pub price_version:u64,pub tariff_witness:Hash,pub plan_witness:Hash,
    pub actual_upper:Amount,pub now_ms:u64,
}
pub struct Ledger<J:OwnedJournal>{journal:J,projection:Projection,owner:Uuid,frozen:bool}
impl<J:OwnedJournal> Ledger<J>{
    pub fn open(mut journal:J,budget:Option<BudgetSpec>)->Result<Self>{
        let records=journal.load()?;ensure!(records.len()<=MAX_RECORDS,"Maintenance journal bound");
        let mut p=Projection::default();for record in &records{p.apply(record)?;}
        let mut ledger=Self{journal,projection:p,owner:Uuid::new_v4(),frozen:false};
        if records.is_empty(){ledger.commit(Event::Open{budget:budget.context("Explicit initial budget required")?})?;}
        else if let Some(spec)=budget{ensure!(ledger.projection.budget()?==spec,"Existing session budget cannot be reset or replaced");}
        Ok(ledger)
    }
    pub fn view(&self)->Result<BudgetView>{
        let p=&self.projection;let b=p.budget()?;
        Ok(BudgetView{logical:b.logical,currency:b.currency,cap:b.cap,spent:p.spent,reserved:p.held,
            calls_remaining:MAX_MAINTENANCE_CALLS.saturating_sub(p.rows.len()) as u8,
            blocked:self.frozen||p.blocked,unresolved:p.rows.values().any(|r|matches!(r.state,State::Reserved|State::Admitted)),head:p.head})
    }
    fn commit(&mut self,event:Event)->Result<()>{
        ensure!(!self.frozen,"Maintenance journal commit uncertain; reopen authoritative ledger");
        let record=Record::create(self.projection.sequence+1,self.projection.head,event)?;
        let mut next=self.projection.clone();next.apply(&record)?;
        match self.journal.append(self.projection.head,&record){
            AppendOutcome::Committed(head) if head==record.digest=>{self.projection=next;Ok(())},
            AppendOutcome::Rejected=>bail!("Maintenance journal rejected without commit"),
            _=>{self.frozen=true;bail!("Maintenance journal outcome uncertain; no dispatch or automatic retry")},
        }
    }
    /// The policy produces a complete quote from actual accepted route,
    /// pricing witness, observed tokens and current cumulative budget. This
    /// first host lane reserves exactly one paid contact; multi-refresh
    /// schedules require fresh, independently reviewed next-step planning.
    pub fn prepare(&self,actor:ReaderActor,input:&Input<'_>,tariff_witness:Hash,plan_witness:Hash)->Result<MaintenanceReview>{
        actor.validate()?;let v=self.view()?;
        ensure!(actor.logical==v.logical&&!v.blocked&&!v.unresolved&&input.role==ReaderRole::Assistant
            &&input.budget.currency==v.currency.as_str()&&input.budget.ceiling==v.cap
            &&input.budget.spent_and_reserved==v.spent.checked_add(v.reserved).context("Maintenance budget overflow")?
            &&input.budget.maintenance_calls_remaining<=v.calls_remaining,"Maintenance budget/source must match current ledger");
        let d=reader_maintenance::decide(input);
        let Quote{idle_upper_bound,maintenance_calls,..}=d.quote.context("No feasible priced maintenance decision")?;
        ensure!(maintenance_calls==1,"Only one reviewed paid contact per intent");
        let (action,offset)=match d.selected{
            Plan::AutoCompact=>(PaidAction::Compact,0),
            Plan::HotHoldRefresh=>(PaidAction::Refresh,input.keep_warm.as_ref().context("No reviewed refresh")?.steps.first().context("No refresh step")?.offset_seconds),
            _=>bail!("No paid maintenance action selected"),
        };
        let pricing=input.pricing.context("Exact price freshness unavailable")?;
        ensure!(tariff_witness==hash(&serde_json::to_vec(input.overview)?),"Maintenance quote must bind the exact sourced catalog offer and tariffs");
        let scheduled_ms=pricing.assessment_now_ms.checked_add(u64::from(offset)*1000).context("Maintenance time overflow")?;
        let expires_exclusive_ms=scheduled_ms.checked_add(MAX_APPROVAL_MS).context("Maintenance time overflow")?.min(pricing.verified_valid_until_exclusive_ms)
            .min(pricing.catalog_generated_at_ms.checked_add(reader_maintenance::MAX_CATALOG_PRICE_AGE_MS).context("Maintenance price age overflow")?);
        let intent=ExactIntent{call:Uuid::new_v4(),actor,action,price_version:pricing.catalog_version,tariff_witness,plan_witness,
            upper:idle_upper_bound,scheduled_ms,expires_exclusive_ms};
        intent.validate()?;Ok(MaintenanceReview{owner:self.owner,head:v.head,intent})
    }
    pub fn reserve(&mut self,review:MaintenanceReview,owner_approved:bool,current:ReaderActor,now_ms:u64)->Result<ReservedCall>{
        ensure!(owner_approved&&review.owner==self.owner&&review.head==self.projection.head&&review.intent.actor==current
            &&now_ms>0&&now_ms<review.intent.expires_exclusive_ms
            &&review.intent.scheduled_ms.saturating_sub(now_ms)<=MAX_APPROVAL_MS,
            "Maintenance owner approval stale or denied");
        self.commit(Event::Reserve{intent:review.intent})?;
        Ok(ReservedCall{owner:self.owner,intent:review.intent})
    }
    pub fn admit(&mut self,permit:ReservedCall,current:WriterAdmission)->Result<AdmittedCall>{
        let i=permit.intent;
        ensure!(permit.owner==self.owner&&current.actor==i.actor&&current.price_version==i.price_version
            &&current.tariff_witness==i.tariff_witness&&current.plan_witness==i.plan_witness
            &&current.actual_upper<=i.upper,"Maintenance writer proof changed; no admission");
        self.commit(Event::Admit{call:i.call,actor:i.actor,at_ms:current.now_ms})?;
        Ok(AdmittedCall{owner:self.owner,intent:i})
    }
    pub fn verify_reserved(&self,permit:&ReservedCall)->Result<ReservationWitness>{
        ensure!(!self.frozen&&permit.owner==self.owner&&!self.projection.blocked,"Reservation is not current");
        let row=self.projection.row(permit.intent.call,permit.intent.actor,State::Reserved)?;
        ensure!(row.intent==permit.intent,"Reservation content changed");
        Ok(ReservationWitness{intent:row.intent})
    }
    pub fn verify_settled(&self,intent:ExactIntent)->Result<SettlementWitness>{
        ensure!(!self.frozen,"Settlement journal outcome uncertain");
        let row=*self.projection.rows.get(&intent.call).context("Unknown maintenance settlement")?;
        ensure!(row.intent==intent&&matches!(row.state,State::Settled|State::Released),"Maintenance settlement unavailable");
        Ok(SettlementWitness{intent})
    }
    pub fn release_unadmitted(&mut self,permit:ReservedCall)->Result<()>{
        ensure!(permit.owner==self.owner,"Foreign maintenance reservation");
        self.commit(Event::ReleaseBeforeAdmit{call:permit.intent.call,actor:permit.intent.actor})
    }
    pub fn settle(&mut self,receipt:AdmittedCall,result:Settlement)->Result<()>{
        ensure!(receipt.owner==self.owner,"Foreign maintenance admission");
        let outcome=self.commit(Event::Settle{call:receipt.intent.call,actor:receipt.intent.actor,result});
        if outcome.is_err(){self.frozen=true;}outcome
    }
    pub fn observe_user_turn(&mut self,actor:ReaderActor,turn_receipt:Hash,amount:Option<Amount>)->Result<()>{
        let outcome=self.commit(Event::UserTurn{actor,turn_receipt,amount});
        if outcome.is_err(){self.frozen=true;}outcome
    }
    /// Recovery never reissues a reservation/admission token from the log.
    /// A separately reviewed host may settle exact unresolved call records
    /// only after the actual worker is known reaped and unable to dispatch.
    pub fn unresolved(&self)->Vec<ExactIntent>{
        self.projection.rows.values().filter(|r|matches!(r.state,State::Reserved|State::Admitted)).map(|r|r.intent).collect()
    }
    pub fn retire_reaped(&mut self,intent:ExactIntent,owner_reviewed_reaped:bool)->Result<()>{
        let r=*self.projection.rows.get(&intent.call).context("Unknown maintenance operation")?;
        ensure!(owner_reviewed_reaped&&r.intent==intent,"Maintenance recovery must bind exact reaped actor/call");
        match r.state{
            State::Reserved=>self.commit(Event::ReleaseBeforeAdmit{call:intent.call,actor:intent.actor}),
            State::Admitted=>self.commit(Event::Settle{call:intent.call,actor:intent.actor,result:Settlement::Uncertain}),
            _=>bail!("Maintenance operation already settled"),
        }
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    use litshop_plugins::agent_settings_projection::{Catalog,reader_maintenance::*};
    use rusqlite::{Connection,OptionalExtension,params};
    use std::path::Path;
    /// Actual disposable SQLite append CAS fixture. Not used by production,
    /// no arbitrary device database/path admission is exposed.
    struct Journal{conn:Connection,unknown_after:bool}
    impl Journal{
        fn open(path:&Path)->Result<Self>{
            let conn=Connection::open(path)?;
            conn.execute_batch("PRAGMA synchronous=FULL; CREATE TABLE IF NOT EXISTS journal(seq INTEGER PRIMARY KEY,digest BLOB NOT NULL,body BLOB NOT NULL)")?;
            Ok(Self{conn,unknown_after:false})
        }
    }
    impl OwnedJournal for Journal{
        fn load(&mut self)->Result<Vec<Record>>{
            let mut stmt=self.conn.prepare("SELECT body FROM journal ORDER BY seq")?;
            let rows=stmt.query_map([],|r|r.get::<_,Vec<u8>>(0))?;
            Ok(rows.map(|r|->Result<Record>{Ok(serde_json::from_slice(&r?)?)}).collect::<Result<Vec<_>>>()?)
        }
        fn append(&mut self,expected:Hash,record:&Record)->AppendOutcome{
            let result=(||->Result<bool>{
                let tx=self.conn.transaction()?;
                let prior=tx.query_row("SELECT digest FROM journal ORDER BY seq DESC LIMIT 1",[],|r|r.get::<_,Vec<u8>>(0)).optional()?;
                if prior.as_deref().unwrap_or(&[0;32])!=expected.as_slice(){return Ok(false)}
                tx.execute("INSERT INTO journal VALUES(?1,?2,?3)",params![record.sequence as i64,record.digest.as_slice(),serde_json::to_vec(record)?])?;
                tx.commit()?;Ok(true)
            })();
            match result{Ok(true) if !self.unknown_after=>AppendOutcome::Committed(record.digest),Ok(false)=>AppendOutcome::Rejected,_=>AppendOutcome::Unknown}
        }
    }
    fn actor()->ReaderActor{ReaderActor{logical:LogicalReader{conversation:Uuid::new_v4(),library_identity:[1;32],source_selection:[2;32]},
        actor:Uuid::new_v4(),epoch:[3;16],config_revision:1,accepted_configuration:[4;32],retained_prefix:[5;32]}}
    fn budget(a:ReaderActor)->BudgetSpec{BudgetSpec{logical:a.logical,currency:Currency::Usd,cap:1_000_000_000_000,known_prior:Some(0)}}
    fn prepare(ledger:&Ledger<Journal>,actor:ReaderActor)->Result<(MaintenanceReview,u64)>{
        let catalog=Catalog::bundled_reference()?;let meta=catalog.meta()?.context("Bundled catalog missing")?;
        let overview=catalog.resolve("openai","gpt-6.3-astra")?.context("Sourced fixture tariff missing")?;
        let now=meta.generated_at_ms+60_000;let steps=[BillingTime{offset_seconds:60,provider_local:None}];
        let v=ledger.view()?;
        let input=Input{role:ReaderRole::Assistant,strategy:Strategy::HotHold,overview:&overview,
            // Simulated owner-proved route/capability. This fixture never
            // launches/contacts OpenAI or claims ACP supports refresh.
            accepted:AcceptedOffer{provider_id:"openai",api_model_id:"gpt-6.3-astra",current:true,text_supported:true,
                limits:ActualLimits{context:10000,input:9000,output:1000},billing:CacheBilling::ImplicitRead,tier_basis:TierBasis::TotalInput},
            observed:ContextObservation{usage:ObservedUsage{reported_input:Some(1000),read:Some(800),write:Some(0)},
                retained_prefix_tokens:1000,fixed_document_role_tokens:100,cacheable_prefix_tokens:800,reusable_read_tokens:Some(800)},
            pricing:Some(PricingWitness{catalog_version:meta.catalog_version,current_catalog_version:meta.catalog_version,
                catalog_generated_at_ms:meta.generated_at_ms,assessment_now_ms:now,verified_valid_from_ms:meta.generated_at_ms,
                verified_valid_until_exclusive_ms:now+600_000}),
            cache:Some(CacheObservation{remaining_seconds:120}),next:Some(NextTurn{suffix_tokens:100,output_tokens:100,
                time:BillingTime{offset_seconds:200,provider_local:None}}),reviewed_cold_continuation:true,
            keep_warm:Some(KeepWarm{reviewed_same_prefix_refresh:true,ttl_after_refresh_seconds:300,suffix_tokens:1,output_tokens:1,steps:&steps}),
            compact:None,budget:Budget{currency:"USD",ceiling:v.cap,spent_and_reserved:v.spent+v.reserved,
                maintenance_calls_remaining:v.calls_remaining,since_last_maintenance_seconds:None}};
        Ok((ledger.prepare(actor,&input,hash(&serde_json::to_vec(&overview)?),[9;32])?,now))
    }
    fn writer(intent:ExactIntent)->WriterAdmission{WriterAdmission{actor:intent.actor,price_version:intent.price_version,
        tariff_witness:intent.tariff_witness,plan_witness:intent.plan_witness,actual_upper:intent.upper,now_ms:intent.scheduled_ms}}
    #[test]fn exact_reserve_admit_settle_budget_and_reopen()->Result<()>{
        let t=tempfile::tempdir()?;let p=t.path().join("ledger.sqlite3");let actor=actor();let spec=budget(actor);
        let mut ledger=Ledger::open(Journal::open(&p)?,Some(spec))?;
        let (review,now)=prepare(&ledger,actor)?;let intent=review.intent();
        let permit=ledger.reserve(review,true,actor,now)?;assert!(ledger.verify_reserved(&permit).is_ok());assert_eq!(ledger.view()?.reserved,intent.upper);
        let admission=ledger.admit(permit,writer(intent))?;assert!(ledger.view()?.unresolved);
        let paid=intent.upper/2;
        ledger.settle(admission,Settlement::Known{amount:paid,usage_receipt:[6;32]})?;
        assert!(ledger.verify_settled(intent).is_ok());assert_eq!(ledger.view()?.reserved,0);assert_eq!(ledger.view()?.spent,paid);
        ledger.observe_user_turn(actor,[7;32],Some(5))?;assert_eq!(ledger.view()?.spent,paid+5);
        drop(ledger);
        let ledger=Ledger::open(Journal::open(&p)?,Some(spec))?;
        assert_eq!(ledger.view()?.spent,paid+5);assert!(!ledger.view()?.unresolved);
        assert!(Ledger::open(Journal::open(&p)?,Some(BudgetSpec{cap:spec.cap+1,..spec})).is_err());
        Ok(())
    }
    #[test]fn unknown_committed_admission_no_replay_and_reaped_settlement()->Result<()>{
        let t=tempfile::tempdir()?;let p=t.path().join("ledger.sqlite3");let a=actor();
        let mut ledger=Ledger::open(Journal::open(&p)?,Some(budget(a)))?;
        let (review,now)=prepare(&ledger,a)?;let permit=ledger.reserve(review,true,a,now)?;let intent=permit.intent();
        ledger.journal.unknown_after=true;assert!(ledger.admit(permit,writer(intent)).is_err());
        assert!(ledger.view()?.blocked);drop(ledger);
        let mut ledger=Ledger::open(Journal::open(&p)?,None)?;
        assert_eq!(ledger.unresolved(),vec![intent]);assert!(prepare(&ledger,a).is_err());
        assert!(ledger.retire_reaped(intent,false).is_err());ledger.retire_reaped(intent,true)?;
        assert!(ledger.verify_settled(intent).is_ok());assert!(ledger.view()?.blocked);
        assert_eq!(ledger.view()?.spent,intent.upper);assert_eq!(ledger.view()?.reserved,0);
        assert!(prepare(&ledger,a).is_err());assert!(ledger.retire_reaped(intent,true).is_err());
        Ok(())
    }
    #[test]fn actual_cost_over_reservation_is_recorded_and_blocks_further_paid_work()->Result<()>{
        let t=tempfile::tempdir()?;let p=t.path().join("ledger.sqlite3");let a=actor();
        let mut ledger=Ledger::open(Journal::open(&p)?,Some(budget(a)))?;
        let (review,now)=prepare(&ledger,a)?;let permit=ledger.reserve(review,true,a,now)?;let intent=permit.intent();
        let admission=ledger.admit(permit,writer(intent))?;
        ledger.settle(admission,Settlement::Known{amount:intent.upper+1,usage_receipt:[8;32]})?;
        assert_eq!(ledger.view()?.spent,intent.upper+1);assert!(ledger.view()?.blocked);assert!(prepare(&ledger,a).is_err());
        drop(ledger);let ledger=Ledger::open(Journal::open(&p)?,None)?;
        assert_eq!(ledger.view()?.spent,intent.upper+1);assert!(ledger.view()?.blocked);
        Ok(())
    }
    #[test]fn stale_actor_unknown_usage_and_unknown_reserve_fail_closed()->Result<()>{
        let t=tempfile::tempdir()?;let p=t.path().join("ledger.sqlite3");let a=actor();
        let mut ledger=Ledger::open(Journal::open(&p)?,Some(budget(a)))?;
        let (review,now)=prepare(&ledger,a)?;let old=ledger.view()?.head;
        assert!(ledger.reserve(review,true,ReaderActor{config_revision:2,..a},now).is_err());assert_eq!(ledger.view()?.head,old);
        let (review,now)=prepare(&ledger,a)?;let intent=review.intent();ledger.journal.unknown_after=true;
        assert!(ledger.reserve(review,true,a,now).is_err());assert!(ledger.view()?.blocked);drop(ledger);
        let mut ledger=Ledger::open(Journal::open(&p)?,None)?;assert_eq!(ledger.unresolved(),vec![intent]);
        ledger.retire_reaped(intent,true)?;assert_eq!(ledger.view()?.spent,0);
        ledger.observe_user_turn(a,[8;32],None)?;assert!(ledger.view()?.blocked);assert!(prepare(&ledger,a).is_err());
        Ok(())
    }
}
