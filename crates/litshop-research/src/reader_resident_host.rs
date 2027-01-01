//! Owned reader-resident lifecycle, separate from any GPUI panel. The manager
//! belongs to a background host owner, not a rendered entity or provider.
//! Its only actor port observes, closes and physically reaps. It cannot send
//! a model prompt, refresh cache, compact context or acquire an authority.
use anyhow::{ensure,Context,Result};
use litshop_plugins::agent_settings_projection::reader_maintenance::Strategy;
use std::collections::BTreeMap;
use uuid::Uuid;
use crate::reader_maintenance_ledger::{LogicalReader,ReaderActor,ExactIntent,ReservationWitness,SettlementWitness,PaidAction};

pub const MAX_RESIDENT_ACTORS:usize=4;
pub const MAX_LOGICAL_READERS:usize=32;
pub const MAX_REVIEW_AGE_MS:u64=120_000;
#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub enum PhysicalPhase{Opening,Idle,Busy,Closing,Reaped,Failed}
#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub struct ActualActor{
    pub binding:ReaderActor,pub phase:PhysicalPhase,pub source_current:bool,pub outstanding_turn:bool,
}
/// Implemented only by an already owner-reviewed, owned actual worker.
/// Reaped means the owned physical worker has joined and its lease is
/// released, not merely a provider status string. Dropping the manager
/// must join all retained workers; run it only on a dedicated host lane.
/// No generic prompt/send API is available through this port.
pub trait OwnedReaderActor{
    fn observe(&self)->Result<ActualActor>;
    /// Explicit reattach may perform a full bounded physical saved-source
    /// check in addition to the lightweight idle observation.
    fn verify_attach(&self,expected:ReaderActor)->Result<()>{
        let a=self.observe()?;
        ensure!(a.binding==expected&&a.source_current,"Reader source/actor changed");Ok(())
    }
    /// Exact owner close must recheck the same live actor/config and idle
    /// state at actual worker command admission (not just a prior view).
    fn request_close_checked(&mut self,expected:ReaderActor,idle_only:bool)->Result<()>;
    /// Unconditional local shutdown of this *already owned* worker on
    /// revocation/failure/host teardown; idempotent, no new provider work.
    fn request_shutdown_owned(&mut self)->Result<()>;
    fn try_reap(&mut self)->Result<bool>;
    fn close_and_join(&mut self);
}
#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub enum ResidentPhase{Detached,Attached,Stopping,Stopped,Blocked}
#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub struct ResidentView{
    pub logical:LogicalReader,pub actor:Option<ReaderActor>,pub phase:ResidentPhase,pub actual:Option<PhysicalPhase>,
    pub strategy:Strategy,pub maintenance_held:bool,
}
/// Move-only activation and stop reviews. The worker itself must have
/// separately completed normal reviewed provider launch authorization.
pub struct ActivationReview{owner:Uuid,revision:u64,logical:LogicalReader,expected:ReaderActor,expires_ms:u64}
pub struct StopReview{owner:Uuid,revision:u64,actor:ReaderActor,idle_only:bool,expires_ms:u64}
/// Ephemeral attachment only. Dropping a view token carries no actor close
/// or provider operation; host calls detach on explicit UI lifetime event.
/// A later attach invalidates old view callbacks on the same logical record.
pub struct ViewTicket{owner:Uuid,logical:LogicalReader,actor:ReaderActor,token:Uuid}
impl ViewTicket{pub fn actor(&self)->ReaderActor{self.actor}}
struct Slot<A:OwnedReaderActor>{
    logical:LogicalReader,actor:Option<A>,binding:Option<ReaderActor>,phase:ResidentPhase,
    view:Option<Uuid>,strategy:Strategy,held_intent:Option<ExactIntent>,close_requested:bool,
    /// Same logical ID retains its budget ledger in a separate owner
    /// storage. This manager stores no provider charge or credentials.
}
pub struct ReaderResidentHost<A:OwnedReaderActor>{owner:Uuid,revision:u64,slots:BTreeMap<Uuid,Slot<A>>,retired:Vec<(Uuid,[u8;16])>}
impl<A:OwnedReaderActor> Default for ReaderResidentHost<A>{
    fn default()->Self{Self{owner:Uuid::new_v4(),revision:0,slots:BTreeMap::new(),retired:vec![]}}
}
impl<A:OwnedReaderActor> ReaderResidentHost<A>{
    fn changed(&mut self)->Result<()>{self.revision=self.revision.checked_add(1).context("Reader resident host revision exhausted")?;Ok(())}
    fn slot(&self,logical:LogicalReader)->Result<&Slot<A>>{
        logical.validate()?;let slot=self.slots.get(&logical.conversation).context("Logical reading session unavailable")?;
        ensure!(slot.logical==logical,"Reader source identity changed");Ok(slot)
    }
    fn slot_mut(&mut self,logical:LogicalReader)->Result<&mut Slot<A>>{
        logical.validate()?;let slot=self.slots.get_mut(&logical.conversation).context("Logical reading session unavailable")?;
        ensure!(slot.logical==logical,"Reader source identity changed");Ok(slot)
    }
    fn available(&self,logical:LogicalReader)->Result<()>{
        logical.validate()?;
        if let Some(slot)=self.slots.get(&logical.conversation){
            ensure!(slot.logical==logical&&slot.actor.is_none()&&slot.binding.is_none()&&slot.held_intent.is_none()&&slot.phase==ResidentPhase::Stopped,
                "Reader still owns an actor, unresolved intent or different source");
        }else{ensure!(self.slots.len()<MAX_LOGICAL_READERS,"Logical Reader resident limit")}
        ensure!(self.slots.values().filter(|s|s.actor.is_some()).count()<MAX_RESIDENT_ACTORS,"Reader resident actor capacity exhausted");
        Ok(())
    }
    /// Existing owner-reviewed actual worker creation remains a distinct
    /// operation outside this manager. This review adopts its exact binding,
    /// not a guessed/default provider or arbitrary session.
    pub fn prepare_activation(&self,expected:ReaderActor,now_ms:u64)->Result<ActivationReview>{
        expected.validate()?;self.available(expected.logical)?;
        ensure!(now_ms>0,"Invalid Reader activation time");
        Ok(ActivationReview{owner:self.owner,revision:self.revision,logical:expected.logical,expected,
            expires_ms:now_ms.checked_add(MAX_REVIEW_AGE_MS).context("Reader review expiration overflow")?})
    }
    /// On rejected adoption the caller retains the worker and must retire/
    /// reap it through its own existing owner lifecycle. It isn't dropped
    /// or silently taken into this resident host.
    pub fn activate(&mut self,review:ActivationReview,worker:A,owner_approved:bool,now_ms:u64)->std::result::Result<(),(A,anyhow::Error)>{
        let validation=(||->Result<()>{
            ensure!(owner_approved&&review.owner==self.owner&&review.revision==self.revision&&now_ms>0&&now_ms<review.expires_ms,
                "Reader resident activation denied or stale");
            self.available(review.logical)?;
            let actual=worker.observe()?;
            ensure!(actual.binding==review.expected&&actual.source_current&&!actual.outstanding_turn&&actual.phase==PhysicalPhase::Idle,
                "Actual Reader is not the exact approved idle actor");
            // A new config/actor may continue the same logical reader only
            // after its previous owned worker has joined. No auto takeover.
            ensure!(self.retired.len()<256&&self.retired.iter().all(|(actor,epoch)|*actor!=actual.binding.actor&&*epoch!=actual.binding.epoch)
                &&self.slots.values().all(|slot|slot.binding.is_none_or(|b|b.actor!=actual.binding.actor&&b.epoch!=actual.binding.epoch)),
                "Reader actor already owned");
            self.changed()?;Ok(())
        })();
        if let Err(error)=validation{return Err((worker,error))}
        let strategy=self.slots.get(&review.logical.conversation).map_or(Strategy::Optimal,|s|s.strategy);
        self.slots.insert(review.logical.conversation,Slot{logical:review.logical,actor:Some(worker),binding:Some(review.expected),
            phase:ResidentPhase::Detached,view:None,strategy,held_intent:None,close_requested:false});
        Ok(())
    }
    fn observed(slot:&Slot<A>)->Result<ActualActor>{
        let worker=slot.actor.as_ref().context("Reader actor is not active")?;
        let actual=worker.observe()?;
        ensure!(slot.binding==Some(actual.binding)&&actual.source_current,"Reader actor/config/source changed");
        Ok(actual)
    }
    pub fn view(&self,logical:LogicalReader)->Result<ResidentView>{
        let slot=self.slot(logical)?;
        let actual=Self::observed(slot).ok();
        let phase=if slot.actor.is_some()&&actual.is_none()&&slot.phase!=ResidentPhase::Stopping{ResidentPhase::Blocked}else{slot.phase};
        Ok(ResidentView{logical,actor:slot.binding,phase,actual:actual.map(|a|a.phase),strategy:slot.strategy,
            maintenance_held:slot.held_intent.is_some()})
    }
    /// Exact off-frame full source check for a separate owner operation
    /// such as opening its device ledger, without changing view attachment.
    pub(crate) fn verify_idle_actor(&self,expected:ReaderActor)->Result<()>{
        let slot=self.slot(expected.logical)?;
        ensure!(slot.binding==Some(expected)&&matches!(slot.phase,ResidentPhase::Detached|ResidentPhase::Attached),"Reader actor not resident");
        slot.actor.as_ref().context("Reader worker unavailable")?.verify_attach(expected)?;
        let actual=Self::observed(slot)?;
        ensure!(actual.binding==expected&&actual.phase==PhysicalPhase::Idle&&!actual.outstanding_turn,"Reader actor changed or not idle");Ok(())
    }
    /// Owner opens/reattaches an exact same logical source and actor. No
    /// provider contact, launch, or history replay. One attached view only.
    pub fn attach(&mut self,expected:ReaderActor)->Result<ViewTicket>{
        let slot=self.slot(expected.logical)?;
        slot.actor.as_ref().context("Reader worker unavailable")?.verify_attach(expected)?;
        let actual=Self::observed(slot)?;
        ensure!(slot.binding==Some(expected)&&actual.binding==expected&&matches!(slot.phase,ResidentPhase::Detached|ResidentPhase::Attached)
            &&matches!(actual.phase,PhysicalPhase::Idle|PhysicalPhase::Busy),"Cannot attach stale/closing Reader actor");
        let token=Uuid::new_v4();let owner=self.owner;self.changed()?;
        let slot=self.slot_mut(expected.logical)?;slot.view=Some(token);slot.phase=ResidentPhase::Attached;
        Ok(ViewTicket{owner,logical:expected.logical,actor:expected,token})
    }
    pub fn view_current(&self,ticket:&ViewTicket)->bool{
        ticket.owner==self.owner&&self.slot(ticket.logical).is_ok_and(|s|s.view==Some(ticket.token)&&s.binding==Some(ticket.actor)
            &&s.phase==ResidentPhase::Attached&&Self::observed(s).is_ok_and(|a|matches!(a.phase,PhysicalPhase::Idle|PhysicalPhase::Busy)))
    }
    pub fn detach(&mut self,ticket:ViewTicket)->Result<()>{
        // Old window close callbacks cannot detach the new owner view.
        ensure!(self.view_current(&ticket),"Stale Reader view");
        self.changed()?;let s=self.slot_mut(ticket.logical)?;s.view=None;s.phase=ResidentPhase::Detached;Ok(())
    }
    /// Strategy preference is per logical conversation. Never a dispatch.
    /// Stop has a separate owner-reviewed exact worker retirement.
    pub fn set_strategy(&mut self,ticket:&ViewTicket,strategy:Strategy)->Result<()>{
        ensure!(self.view_current(ticket),"Stale Reader strategy owner");
        let actual=Self::observed(self.slot(ticket.logical)?)?;
        ensure!(actual.phase==PhysicalPhase::Idle&&!actual.outstanding_turn,"Reader strategy requires idle actor");
        self.changed()?;self.slot_mut(ticket.logical)?.strategy=strategy;Ok(())
    }
    /// A maintenance reservation must come from the exact independent
    /// durable ledger; this pins its identity but does not contact provider.
    /// Both attached and detached owner-approved residents may retain a
    /// reservation. No view detach itself creates one or keeps cache alive.
    pub fn hold_intent(&mut self,proof:ReservationWitness)->Result<()>{
        let intent=proof.intent();
        let s=self.slot(intent.actor.logical)?;let a=Self::observed(s)?;
        let strategy_current=match (s.strategy,intent.action){
            (Strategy::Optimal,_)|(Strategy::HotHold,PaidAction::Refresh)|(Strategy::AutoCompact,PaidAction::Compact)=>true,_=>false,
        };
        ensure!(s.binding==Some(intent.actor)&&s.held_intent.is_none()&&matches!(s.phase,ResidentPhase::Detached|ResidentPhase::Attached)
            &&strategy_current&&a.phase==PhysicalPhase::Idle&&!a.outstanding_turn,
            "Reader maintenance exact idle/ledger witness unavailable");
        self.changed()?;self.slot_mut(intent.actor.logical)?.held_intent=Some(intent);Ok(())
    }
    /// A settled exact ledger must clear the same intent. Failure remains
    /// held and blocks replacement; no implicit replay or budget reset.
    pub fn release_intent(&mut self,proof:SettlementWitness)->Result<()>{
        let intent=proof.intent();let s=self.slot(intent.actor.logical)?;
        ensure!(s.held_intent==Some(intent),"Reader maintenance settlement not proven");
        self.changed()?;self.slot_mut(intent.actor.logical)?.held_intent=None;Ok(())
    }
    /// Owner prepares an exact actor stop. Idle-only is the normal strategy;
    /// separate explicit shutdown can also cancel a running actor to reap.
    pub fn prepare_stop(&self,actor:ReaderActor,idle_only:bool,now_ms:u64)->Result<StopReview>{
        let slot=self.slot(actor.logical)?;
        ensure!(slot.binding==Some(actor)&&slot.actor.is_some()&&(!idle_only||slot.held_intent.is_none())&&slot.phase!=ResidentPhase::Stopping&&now_ms>0,
            "Reader actor already stopped/stopping or maintenance settlement unresolved");
        if idle_only{let a=Self::observed(slot)?;ensure!(a.phase==PhysicalPhase::Idle&&!a.outstanding_turn,"Reader actor is not idle")}
        Ok(StopReview{owner:self.owner,revision:self.revision,actor,idle_only,
            expires_ms:now_ms.checked_add(MAX_REVIEW_AGE_MS).context("Reader stop review overflow")?})
    }
    pub fn stop(&mut self,review:StopReview,owner_approved:bool,now_ms:u64)->Result<()>{
        ensure!(owner_approved&&review.owner==self.owner&&review.revision==self.revision&&now_ms>0&&now_ms<review.expires_ms,"Reader stop review denied/stale");
        // Reprepare exact checks before real actor close. Don't claim a
        // successful stop until try_reap proves actual physical teardown.
        let valid=self.prepare_stop(review.actor,review.idle_only,now_ms)?;drop(valid);
        self.changed()?;
        let slot=self.slot_mut(review.actor.logical)?;
        // The actor port independently performs the actual idle/identity
        // fence. A stale or uncertain request is NOT a successful stop and
        // must not be silently retried as an unconditional cancellation.
        slot.actor.as_mut().context("Reader worker unavailable")?.request_close_checked(review.actor,review.idle_only)?;
        slot.view=None;slot.phase=ResidentPhase::Stopping;slot.close_requested=true;Ok(())
    }
    /// Bounded host poll. A source/config change blocks any maintenance and
    /// prompts owner review; revoked or failed physical actor is asked to
    /// close, but its slot stays occupied until the actual worker joins.
    /// No cache renewals/compaction calls happen here.
    pub fn poll(&mut self,logical:LogicalReader)->Result<ResidentView>{
        let mut retired=None;let mut changed=false;
        let slot=self.slot_mut(logical)?;
        if let Some(worker)=slot.actor.as_mut(){
            let current=worker.observe();
            if slot.phase!=ResidentPhase::Stopping{
                let invalid=current.as_ref().is_err()||current.as_ref().is_ok_and(|a|a.binding!=slot.binding.unwrap()
                    ||!a.source_current||matches!(a.phase,PhysicalPhase::Failed|PhysicalPhase::Closing|PhysicalPhase::Reaped));
                if invalid{
                    slot.phase=ResidentPhase::Stopping;slot.view=None;changed=true;
                    slot.close_requested=worker.request_shutdown_owned().is_ok(); // still retain it until physical reap
                }
            }
            // A local close failure never releases ownership. Retry only
            // idempotent local shutdown (not any maintenance/model contact).
            if slot.phase==ResidentPhase::Stopping&&!slot.close_requested{slot.close_requested=worker.request_shutdown_owned().is_ok();}
            if slot.phase==ResidentPhase::Stopping&&worker.try_reap()?{
                retired=slot.binding.map(|b|(b.actor,b.epoch));slot.actor=None;slot.binding=None;slot.view=None;slot.phase=ResidentPhase::Stopped;changed=true;
                // held_intent remains if a maintenance receipt is unsettled.
            }
        }
        if let Some(identity)=retired{self.retired.push(identity);}
        if changed{self.changed()?;}
        self.view(logical)
    }
}
impl<A:OwnedReaderActor> Drop for ReaderResidentHost<A>{
    fn drop(&mut self){
        // Host lane owns shutdown even if the last window disappears or
        // a caller unwinds. Port contract must actually terminate/join.
        for s in self.slots.values_mut(){if let Some(worker)=s.actor.as_mut(){worker.close_and_join();}}
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    use std::{sync::{Arc,atomic::{AtomicBool,AtomicU8,Ordering},mpsc},thread,time::{Instant,Duration}};
    struct Peer{
        binding:ReaderActor,phase:Arc<AtomicU8>,source:Arc<AtomicBool>,allow_reap:Arc<AtomicBool>,
        close:mpsc::Sender<()>,thread:Option<thread::JoinHandle<()>>,
    }
    impl Peer{
        fn start(binding:ReaderActor)->Self{
            let phase=Arc::new(AtomicU8::new(1));let source=Arc::new(AtomicBool::new(true));let allow_reap=Arc::new(AtomicBool::new(false));
            let (close,rx)=mpsc::channel();let p=phase.clone();let gate=allow_reap.clone();
            let worker=thread::spawn(move||{
                let _=rx.recv();p.store(3,Ordering::Release);
                while !gate.load(Ordering::Acquire){thread::sleep(Duration::from_millis(1));}
            });
            Self{binding,phase,source,allow_reap,close,thread:Some(worker)}
        }
    }
    impl OwnedReaderActor for Peer{
        fn observe(&self)->Result<ActualActor>{
            let phase=match self.phase.load(Ordering::Acquire){1=>PhysicalPhase::Idle,2=>PhysicalPhase::Busy,3=>PhysicalPhase::Closing,_=>PhysicalPhase::Reaped};
            Ok(ActualActor{binding:self.binding,phase,source_current:self.source.load(Ordering::Acquire),outstanding_turn:phase==PhysicalPhase::Busy})
        }
        fn request_close_checked(&mut self,expected:ReaderActor,idle_only:bool)->Result<()>{
            let a=self.observe()?;ensure!(a.binding==expected&&a.source_current&&(!idle_only||a.phase==PhysicalPhase::Idle&&!a.outstanding_turn),"Controlled stale/busy actor");
            self.request_shutdown_owned()
        }
        fn request_shutdown_owned(&mut self)->Result<()>{
            if self.thread.as_ref().is_some_and(|t|!t.is_finished()){let _=self.close.send(());}
            Ok(())
        }
        fn try_reap(&mut self)->Result<bool>{
            if self.thread.as_ref().is_some_and(|t|!t.is_finished()){return Ok(false)}
            if let Some(t)=self.thread.take(){t.join().map_err(|_|anyhow::anyhow!("Controlled actor panicked"))?;}
            self.phase.store(4,Ordering::Release);Ok(true)
        }
        fn close_and_join(&mut self){
            self.allow_reap.store(true,Ordering::Release);let _=self.request_shutdown_owned();
            if let Some(worker)=self.thread.take(){let _=worker.join();}
            self.phase.store(4,Ordering::Release);
        }
    }
    impl Drop for Peer{fn drop(&mut self){self.close_and_join()}}
    fn actor()->ReaderActor{ReaderActor{logical:LogicalReader{conversation:Uuid::new_v4(),library_identity:[1;32],source_selection:[2;32]},
        actor:Uuid::new_v4(),epoch:[3;16],config_revision:1,accepted_configuration:[4;32],retained_prefix:[5;32]}}
    fn activate(host:&mut ReaderResidentHost<Peer>,a:ReaderActor)->Result<(Arc<AtomicU8>,Arc<AtomicBool>,Arc<AtomicBool>)>{
        let worker=Peer::start(a);let (phase,source,gate)=(worker.phase.clone(),worker.source.clone(),worker.allow_reap.clone());
        let review=host.prepare_activation(a,1)?;
        host.activate(review,worker,true,2).map_err(|(mut worker,error)|{worker.close_and_join();error})?;
        Ok((phase,source,gate))
    }
    fn reap(host:&mut ReaderResidentHost<Peer>,a:ReaderActor)->Result<()>{
        let deadline=Instant::now()+Duration::from_secs(5);
        loop{if host.poll(a.logical)?.phase==ResidentPhase::Stopped{return Ok(())}
            ensure!(Instant::now()<deadline,"Physical Reader worker not reaped");thread::sleep(Duration::from_millis(2));}
    }
    #[test]fn detach_reuses_exact_actor_stop_waits_real_thread_and_reopens_same_logical_id()->Result<()>{
        let mut h=ReaderResidentHost::default();let a=actor();
        let (phase,_,gate)=activate(&mut h,a)?;
        let first=h.attach(a)?;h.set_strategy(&first,Strategy::HotHold)?;h.detach(first)?;
        assert_eq!(h.view(a.logical)?.phase,ResidentPhase::Detached);assert_eq!(phase.load(Ordering::Acquire),1);
        // No view is not a stop, no new peer/contact. New view supersedes old.
        let stale=h.attach(a)?;let current=h.attach(a)?;
        assert!(h.detach(stale).is_err());assert!(h.view_current(&current));assert_eq!(h.view(a.logical)?.actor,Some(a));
        assert_eq!(h.view(a.logical)?.strategy,Strategy::HotHold);
        phase.store(2,Ordering::Release);assert!(h.prepare_stop(a,true,3).is_err());
        phase.store(1,Ordering::Release);let review=h.prepare_stop(a,true,3)?;
        h.stop(review,true,4)?;
        assert_eq!(h.poll(a.logical)?.phase,ResidentPhase::Stopping);
        let next=ReaderActor{actor:Uuid::new_v4(),epoch:[8;16],config_revision:2,..a};
        assert!(h.prepare_activation(next,5).is_err());
        gate.store(true,Ordering::Release);reap(&mut h,a)?;
        assert_eq!(phase.load(Ordering::Acquire),4);assert!(h.view(a.logical)?.actor.is_none());
        let old_review=h.prepare_activation(a,6)?;
        assert!(h.activate(old_review,Peer::start(a),true,7).is_err(),"retired actor cannot reanimate");
        let (next_phase,_,_)=activate(&mut h,next)?;
        assert_eq!(h.view(a.logical)?.strategy,Strategy::HotHold);
        // Manager (not view) owns actual worker lifetime even on shutdown.
        drop(h);assert_eq!(next_phase.load(Ordering::Acquire),4);Ok(())
    }
    #[test]fn stale_review_source_revocation_and_host_shutdown_fail_closed()->Result<()>{
        let mut h=ReaderResidentHost::default();let a=actor();let (phase,source,gate)=activate(&mut h,a)?;
        let stop=h.prepare_stop(a,true,10)?;let view=h.attach(a)?;
        assert!(h.stop(stop,true,11).is_err());assert!(h.view_current(&view));
        source.store(false,Ordering::Release);assert!(!h.view_current(&view));
        assert_eq!(h.poll(a.logical)?.phase,ResidentPhase::Stopping);
        gate.store(true,Ordering::Release);reap(&mut h,a)?;
        assert_eq!(phase.load(Ordering::Acquire),4);assert_eq!(h.view(a.logical)?.phase,ResidentPhase::Stopped);
        assert!(h.prepare_activation(ReaderActor{logical:LogicalReader{source_selection:[9;32],..a.logical},..a},12).is_err());
        Ok(())
    }
}
