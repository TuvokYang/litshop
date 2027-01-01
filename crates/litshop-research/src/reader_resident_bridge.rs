//! Concrete owner Reader runtime adoption into the resident host. A normal
//! modal-owned actor has a cancellation lease tied to its window and is
//! deliberately ineligible for transfer. Host-owned launch must be reviewed
//! before open, and adoption waits for exact completed + durably saved turns.
//! There is NO resident send/config/cache-control/compaction entry here.
use super::*;
use crate::{
    reader_resident_host::{ReaderResidentHost,OwnedReaderActor,ActualActor,PhysicalPhase,ActivationReview,StopReview,ViewTicket,ResidentView,ResidentPhase},
    reader_maintenance_ledger::{LogicalReader,ReaderActor,BudgetSpec,Ledger},
    reader_device_journal::{DeviceJournal,DeviceJournalReview,DeviceJournalMode},
    study_project::existing_directory_identity_chain,
};
use litshop_plugins::agent_settings_projection::reader_maintenance::Strategy;
use std::sync::{Mutex,atomic::{AtomicBool,Ordering}};
use std::time::{Instant,Duration};
const ADOPT_REVIEW_AGE:Duration=Duration::from_secs(120);
fn digest<T:serde::Serialize>(value:&T)->Result<[u8;32]>{Ok(Sha256::digest(serde_json::to_vec(value)?).into())}
#[derive(Clone,PartialEq,Eq)]
struct RecordSeal{
    logical:LogicalReader,id:String,revision:u64,record:[u8;32],key:[u8;32],
}
/// Local physical source lease independent of any rendered view. Window
/// Drop is not this lease's revocation; exact source change and owner stop
/// are. The callback retains no path or content accessible to the model.
pub(super) struct HostResidentSource{
    root:PathBuf,canonical:PathBuf,chain:Vec<(u64,u64)>,canonical_chain:Vec<(u64,u64)>,
    library:[u8;32],source:ReaderAssistantSource,selection:[u8;32],
    revoked:AtomicBool,seal:Mutex<Option<RecordSeal>>,
}
impl HostResidentSource{
    fn prepare(reader:&litshop_core::LibraryReader,launch:&ReaderAssistantLaunch)->Result<Arc<Self>>{
        ensure!(launch.purpose==ReaderAssistantKind::Conversation,"Translator cannot become a resident Reader");
        let root=reader.root().to_owned();let chain=existing_directory_identity_chain(&root)?;
        let canonical=root.canonicalize()?;let canonical_chain=existing_directory_identity_chain(&canonical)?;
        ensure!(chain.last().is_some()&&chain.last()==canonical_chain.last(),"Reader physical library changed");
        let library=digest(&("litshop-reader-library-v1",&canonical,&canonical_chain))?;
        let selection=digest(&("litshop-reader-selection-v1",&launch.source,&launch.anchor,
            Sha256::digest(launch.selected.as_bytes()).to_vec()))?;
        let lease=Arc::new(Self{root,canonical,chain,canonical_chain,library,source:launch.source.clone(),selection,
            revoked:AtomicBool::new(false),seal:Mutex::new(None)});
        ensure!(lease.current(),"Reader host source unavailable");Ok(lease)
    }
    fn root_current(&self)->Result<()>{
        ensure!(!self.revoked.load(Ordering::Acquire)&&existing_directory_identity_chain(&self.root)?==self.chain
            &&self.root.canonicalize()?==self.canonical&&existing_directory_identity_chain(&self.canonical)?==self.canonical_chain,
            "Reader host source revoked or library changed");Ok(())
    }
    fn reader(&self)->Result<litshop_core::LibraryReader>{
        self.root_current()?;let reader=litshop_core::LibraryReader::open(&self.root)?;
        ensure!(reader.root()==self.root,"Reader physical library changed");Ok(reader)
    }
    /// Lightweight local manifest observation for idle polling only. A
    /// reattach/adoption separately hashes the actual bounded original and
    /// saved record. No cache-hit or outgoing disclosure proof is inferred.
    fn current(&self)->bool{
        (||->Result<()>{
            let seal=self.seal.lock().map_err(|_|anyhow::anyhow!("Reader seal unavailable"))?.clone();
            let reader=self.reader()?;let manifest=reader.load(&self.source.unit_id)?;
            ensure!(!manifest.deleted&&manifest.id==self.source.unit_id,"Reader document unavailable");
            let attachment=manifest.attachments.iter().find(|a|a.id==self.source.attachment_id&&a.version==self.source.attachment_version)
                .context("Reader attachment changed")?;
            ensure!(match self.source.delta_id.as_ref(){
                None=>attachment.sha256==self.source.sha256,
                Some(id)=>manifest.deltas.iter().any(|d|&d.id==id&&d.attachment_id==attachment.id&&d.attachment_version==attachment.version&&d.sha256==self.source.sha256),
            },"Reader source version changed");
            if let Some(seal)=seal{
                let note=manifest.notes.iter().filter_map(|n|n.reader_assistant.as_ref()).find(|n|n.id==seal.id&&n.revision==seal.revision)
                    .context("Saved resident dialogue changed")?;
                ensure!(digest(&note.key)?==seal.key,"Reader record identity changed");
            }
            self.root_current()?;Ok(())
        })().is_ok()
    }
    fn seal_for(&self,record:&ReaderAssistantRecord)->Result<RecordSeal>{
        record.validate()?;
        ensure!(record.key.kind==ReaderAssistantKind::Conversation&&record.key.source==self.source
            &&digest(&("litshop-reader-selection-v1",&record.key.source,&record.key.anchor,Sha256::digest(record.selected_text.as_bytes()).to_vec()))?==self.selection,
            "Resident record source/selection differs");
        // The first durable lineage ID remains the accounting/logical ID
        // across explicitly reviewed model-generation successors; never
        // reset the budget by using a successor note ID.
        let lineage=record.model_transitions().first().map_or(record.id.as_str(),|s|s.previous_record_id());
        let logical=LogicalReader{conversation:Uuid::parse_str(lineage)?,library_identity:self.library,source_selection:self.selection};
        logical.validate()?;
        let seal=RecordSeal{logical,id:record.id.clone(),revision:record.revision,record:digest(record)?,key:digest(&record.key)?};
        self.verify_record(&seal)?;Ok(seal)
    }
    fn verify_record(&self,seal:&RecordSeal)->Result<()>{
        ensure!(self.current(),"Reader resident source changed");
        let reader=self.reader()?;
        let current=reader.load_current_reader_conversation(&self.source,&seal.id,seal.revision)?;
        ensure!(digest(&current)?==seal.record&&digest(&current.key)?==seal.key,"Exact saved Reader dialogue changed");
        self.root_current()
    }
    fn bind(&self,seal:RecordSeal)->Result<()>{
        self.verify_record(&seal)?;
        let mut held=self.seal.lock().map_err(|_|anyhow::anyhow!("Reader seal unavailable"))?;
        ensure!(held.is_none(),"Reader source already adopted");*held=Some(seal);Ok(())
    }
    fn unbind(&self,seal:&RecordSeal){
        if let Ok(mut held)=self.seal.lock(){if held.as_ref()==Some(seal){*held=None;}}
    }
}
/// Real actual completed pair proof; the runtime records it only when a
/// checked completed reply is eligible to save. Digests include the two
/// exact note timestamps and key, not provider cache identity.
pub(super) struct CompletedPairWitness{turn:u64,key:ReaderAssistantKey,pair:[u8;32]}
impl CompletedPairWitness{
    pub(super) fn new(turn:u64,key:ReaderAssistantKey,question:&str,answer:&str,started:u64,finished:u64)->Result<Self>{
        let pair=vec![ReaderAssistantMessage{role:ReaderAssistantRole::User,text:question.into(),created_at_ms:started},
            ReaderAssistantMessage{role:ReaderAssistantRole::Assistant,text:answer.into(),created_at_ms:finished}];
        Ok(Self{turn,key,pair:digest(&pair)?})
    }
}
/// Explicit host-owned launch review. All original profile/executable/
/// document review and owner approval requirements still apply.
pub struct ReaderResidentLaunchReview{launch:ReaderAssistantLaunch,source:Arc<HostResidentSource>,expires:Instant}
impl ReaderResidentLaunchReview{
    pub fn prepare(launch:ReaderAssistantLaunch,reader:&litshop_core::LibraryReader)->Result<Self>{
        let source=HostResidentSource::prepare(reader,&launch)?;
        Ok(Self{launch,source,expires:Instant::now()+ADOPT_REVIEW_AGE})
    }
    pub fn launch(&self)->&AgentLaunchReview{self.launch.launch()}
    pub fn approve(self,runtime:&mut ReaderAssistantRuntime,owner_approved:bool)->Result<Uuid>{
        ensure!(owner_approved&&Instant::now()<self.expires&&self.source.current(),"Reader host launch denied or expired");
        let lease=self.source.clone();let current=lease.clone();
        let id=runtime.open(self.launch,true,Arc::new(move||current.current()))?;
        runtime.entries.get_mut(&id).context("Reader host actor unavailable")?.resident_source=Some(lease);
        Ok(id)
    }
}
struct ActualBinding{binding:ReaderActor,model:String,epoch:String,seal:RecordSeal}
fn actual_binding(runtime:&ReaderAssistantRuntime,session:Uuid,record:&ReaderAssistantRecord)->Result<ActualBinding>{
    ensure!(runtime.entries.len()==1,"Resident adoption requires exclusive ownership of one Reader runtime");
    let e=runtime.entries.get(&session).context("Reader actor absent")?;
    let lease=e.resident_source.as_ref().context("Ordinary modal Reader authority cannot transfer to resident host")?;
    ensure!(e.launch.purpose==ReaderAssistantKind::Conversation&&e.active.is_none()&&e.sequence>0&&lease.current()
        &&e.resident_completed.len()==e.sequence as usize,"Reader must have only exact completed saved Assistant turns");
    let s=runtime.manager.status(&session.to_string()).context("Reader session unavailable")?;
    ensure!(s.session_epoch==e.epoch&&s.phase==SessionPhase::Ready&&s.active_turn.is_none()&&!s.config_pending&&!s.transcript_persist_failed
        &&!runtime.manager.worker_reaped(&session.to_string(),&e.epoch),"Reader current actor is not idle");
    let caps=s.negotiated.as_ref().context("Actual Reader config missing")?;
    let model=caps.reviewed_reader_model().context("Actual Reader model missing")?.to_owned();
    ensure!(e.accepted_configuration.as_ref().is_some_and(|(rev,m)|*rev==s.config_revision&&m.as_deref()==Some(model.as_str())),
        "Actual Reader configuration changed");
    let config=accepted_config_fingerprint(&e.launch.launch,caps)?;
    AgentRegistry::with_reviewed_profiles(&e.launch.registry,std::slice::from_ref(e.launch.launch.profile()),||Ok(()))?;
    e.launch.check_document(&runtime.guard)?;
    if let Some(pdf)=e.launch.full_pdf.as_ref(){pdf.check_save_current(&lease.root,&runtime.guard,&||lease.current())?;}
    let prior=e.launch.history.as_ref().map_or(&[][..],|h|h.record.messages.as_slice());
    ensure!(record.messages.len()==prior.len()+2*e.resident_completed.len()&&record.messages.get(..prior.len())==Some(prior),"Saved Reader dialogue prefix/length differs");
    if let Some(h)=e.launch.history.as_ref(){
        if let Some(transition)=e.launch.transition_id.as_ref(){
            ensure!(&record.id==transition&&record.model_transitions().last().is_some_and(|s|s.previous_record_id()==h.record.id
                &&s.previous_revision()==h.record.revision),"Saved Reader generation transition differs");
        }else{ensure!(record.id==h.record.id&&record.model_transitions()==h.record.model_transitions(),"Retained Reader record changed");}
    }else{ensure!(record.model_transitions().is_empty(),"Fresh Reader cannot adopt a fabricated model transition");}
    for (index,(witness,pair)) in e.resident_completed.iter().zip(record.messages[prior.len()..].chunks_exact(2)).enumerate(){
        ensure!(witness.turn==index as u64+1&&witness.key==record.key&&witness.pair==digest(&pair)?,
            "Saved Reader pair does not match the actual completed response");
    }
    let seal=lease.seal_for(record)?;
    let retained_prefix=digest(&("litshop-reader-retained-prefix-v1",seal.record,seal.key,&e.launch.policy))?;
    let epoch=*Uuid::parse_str(&e.epoch)?.as_bytes();
    let binding=ReaderActor{logical:seal.logical,actor:session,epoch,config_revision:s.config_revision,accepted_configuration:config,retained_prefix};
    binding.validate()?;Ok(ActualBinding{binding,model,epoch:e.epoch.clone(),seal})
}
struct RuntimeResidentActor{
    runtime:Option<ReaderAssistantRuntime>,exact:ActualBinding,source:Arc<HostResidentSource>,
}
impl RuntimeResidentActor{
    fn into_runtime(mut self)->ReaderAssistantRuntime{
        self.source.unbind(&self.exact.seal);self.runtime.take().expect("adopted Reader runtime")
    }
    fn runtime(&self)->Result<&ReaderAssistantRuntime>{self.runtime.as_ref().context("Reader worker already reaped")}
    fn revalidate_record(&self)->Result<()>{
        let runtime=self.runtime()?;let e=runtime.entries.get(&self.exact.binding.actor).context("Reader actor missing")?;
        self.source.verify_record(&self.exact.seal)?;e.launch.check_document(&runtime.guard)?;
        if let Some(pdf)=e.launch.full_pdf.as_ref(){pdf.check_save_current(&self.source.root,&runtime.guard,&||self.source.current())?;}
        Ok(())
    }
}
impl OwnedReaderActor for RuntimeResidentActor{
    fn observe(&self)->Result<ActualActor>{
        let binding=self.exact.binding;
        let Some(runtime)=self.runtime.as_ref()else{return Ok(ActualActor{binding,phase:PhysicalPhase::Reaped,source_current:false,outstanding_turn:false})};
        let name=binding.actor.to_string();
        if runtime.manager.worker_reaped(&name,&self.exact.epoch){return Ok(ActualActor{binding,phase:PhysicalPhase::Closing,source_current:false,outstanding_turn:false})}
        let deadline=Instant::now()+Duration::from_millis(100);
        let s=loop{
            if let Some(status)=runtime.manager.try_observed_status(&name){break status}
            ensure!(Instant::now()<deadline,"Reader worker observation unavailable");
            std::thread::sleep(Duration::from_millis(5));
        };
        let e=runtime.entries.get(&binding.actor).context("Reader actor unavailable")?;
        let exact=s.session_epoch==self.exact.epoch&&s.config_revision==binding.config_revision&&!s.config_pending
            &&s.negotiated.as_ref().is_some_and(|caps|accepted_config_fingerprint(&e.launch.launch,caps).is_ok_and(|h|h==binding.accepted_configuration))
            &&AgentRegistry::with_reviewed_profiles(&e.launch.registry,std::slice::from_ref(e.launch.launch.profile()),||Ok(())).is_ok();
        let phase=match s.phase{SessionPhase::Opening=>PhysicalPhase::Opening,SessionPhase::Ready=>PhysicalPhase::Idle,
            SessionPhase::Running=>PhysicalPhase::Busy,SessionPhase::Closing|SessionPhase::Closed=>PhysicalPhase::Closing,SessionPhase::Failed=>PhysicalPhase::Failed};
        Ok(ActualActor{binding,phase,source_current:exact&&self.source.current()&&!s.transcript_persist_failed,
            outstanding_turn:s.active_turn.is_some()||e.active.is_some()})
    }
    fn verify_attach(&self,expected:ReaderActor)->Result<()>{
        let a=self.observe()?;ensure!(a.binding==expected&&a.source_current&&a.phase==PhysicalPhase::Idle&&!a.outstanding_turn,"Reader resident attach changed");
        self.revalidate_record()
    }
    fn request_close_checked(&mut self,expected:ReaderActor,idle_only:bool)->Result<()>{
        let a=self.observe()?;
        ensure!(a.binding==expected&&a.source_current&&(!idle_only||a.phase==PhysicalPhase::Idle&&!a.outstanding_turn),"Reader resident stop changed");
        self.runtime()?.manager.close_exact_reader_actor(&expected.actor.to_string(),&self.exact.epoch,expected.config_revision,&self.exact.model,idle_only)
    }
    fn request_shutdown_owned(&mut self)->Result<()>{
        self.source.revoked.store(true,Ordering::Release);
        if let Some(runtime)=self.runtime.as_ref(){runtime.manager.request_owned_worker_close(&self.exact.binding.actor.to_string())?;}
        Ok(())
    }
    fn try_reap(&mut self)->Result<bool>{
        let Some(runtime)=self.runtime.as_mut()else{return Ok(true)};
        // Adoption moved exactly one idle runtime and this port cannot
        // create a turn. Join actual returned handle even if projection
        // lock is poisoned; keep the profile lease until then.
        runtime.manager.reap_returned_owned_workers();
        if runtime.manager.owned_worker_count()!=0{return Ok(false)}
        ensure!(runtime.entries.len()==1&&runtime.entries.contains_key(&self.exact.binding.actor),"Resident runtime ownership changed");
        runtime.entries.remove(&self.exact.binding.actor);self.source.revoked.store(true,Ordering::Release);
        self.runtime=None;Ok(true)
    }
    fn close_and_join(&mut self){
        let _=self.request_shutdown_owned();
        // Not on GUI thread. Retain actual worker/profile lease even on
        // cancellation/poisoned status. No timeout masquerades as reaping.
        while !self.try_reap().unwrap_or(false){
            let _=self.request_shutdown_owned();std::thread::sleep(Duration::from_millis(25));
        }
    }
}
pub struct ActualReaderAdoptionReview{host:ActivationReview,exact:ActualBinding,expires:Instant}
impl ActualReaderAdoptionReview{pub fn actor(&self)->ReaderActor{self.exact.binding}}
/// The real resident host is a background-owned manager, not a window.
/// Only narrow attach/detach/observe/stop/reap/ledger setup is exposed.
#[derive(Default)]
pub struct ActualReaderResidentHost{host:ReaderResidentHost<RuntimeResidentActor>}
impl ActualReaderResidentHost{
    pub fn prepare_adoption(&self,runtime:&ReaderAssistantRuntime,session:Uuid,record:&ReaderAssistantRecord,now_ms:u64)->Result<ActualReaderAdoptionReview>{
        let exact=actual_binding(runtime,session,record)?;
        let host=self.host.prepare_activation(exact.binding,now_ms)?;
        Ok(ActualReaderAdoptionReview{host,exact,expires:Instant::now()+ADOPT_REVIEW_AGE})
    }
    pub fn adopt(&mut self,runtime:ReaderAssistantRuntime,review:ActualReaderAdoptionReview,owner_approved:bool,now_ms:u64)->std::result::Result<(),(ReaderAssistantRuntime,anyhow::Error)>{
        let verify=(||->Result<Arc<HostResidentSource>>{
            ensure!(owner_approved&&Instant::now()<review.expires,"Reader resident adoption denied or expired");
            let e=runtime.entries.get(&review.exact.binding.actor).context("Reader actor unavailable")?;
            let source=e.resident_source.clone().context("Reader host lease absent")?;
            let reader=source.reader()?;let record=reader.load_current_reader_conversation(&source.source,&review.exact.seal.id,review.exact.seal.revision)?;
            let current=actual_binding(&runtime,review.exact.binding.actor,&record)?;
            ensure!(current.binding==review.exact.binding&&current.seal==review.exact.seal&&current.epoch==review.exact.epoch&&current.model==review.exact.model,
                "Reader adoption actor/source/record changed");
            source.bind(review.exact.seal.clone())?;Ok(source)
        })();
        let source=match verify{Ok(s)=>s,Err(e)=>return Err((runtime,e))};
        let worker=RuntimeResidentActor{runtime:Some(runtime),source,exact:review.exact};
        self.host.activate(review.host,worker,true,now_ms).map_err(|(worker,error)|(worker.into_runtime(),error))
    }
    pub fn attach(&mut self,actor:ReaderActor)->Result<ViewTicket>{self.host.attach(actor)}
    pub fn detach(&mut self,ticket:ViewTicket)->Result<()>{self.host.detach(ticket)}
    pub fn view_current(&self,ticket:&ViewTicket)->bool{self.host.view_current(ticket)}
    pub fn view(&self,logical:LogicalReader)->Result<ResidentView>{self.host.view(logical)}
    pub fn poll(&mut self,logical:LogicalReader)->Result<ResidentView>{self.host.poll(logical)}
    pub fn set_strategy(&mut self,ticket:&ViewTicket,strategy:Strategy)->Result<()>{self.host.set_strategy(ticket,strategy)}
    pub fn prepare_stop(&self,actor:ReaderActor,idle_only:bool,now_ms:u64)->Result<StopReview>{self.host.prepare_stop(actor,idle_only,now_ms)}
    pub fn stop(&mut self,review:StopReview,owner_approved:bool,now_ms:u64)->Result<()>{self.host.stop(review,owner_approved,now_ms)}
    /// Separate owner storage review. It neither enables paid contact nor
    /// guesses a starting cost from ACP reported hints.
    pub fn prepare_ledger(&self,actor:ReaderActor,mode:DeviceJournalMode)->Result<ResidentLedgerSetupReview>{
        self.host.verify_idle_actor(actor)?;
        let view=self.host.view(actor.logical)?;
        ensure!(view.actor==Some(actor)&&matches!(view.phase,ResidentPhase::Attached|ResidentPhase::Detached)
            &&view.actual==Some(PhysicalPhase::Idle),"Reader ledger owner actor changed");
        Ok(ResidentLedgerSetupReview{actor,mode,review:DeviceJournalReview::prepare(actor.logical,mode)?})
    }
}
pub struct ResidentLedgerSetupReview{actor:ReaderActor,mode:DeviceJournalMode,review:DeviceJournalReview}
impl ResidentLedgerSetupReview{
    pub fn approve(self,host:&ActualReaderResidentHost,owner_approved:bool,budget:Option<BudgetSpec>)->Result<Ledger<DeviceJournal>>{
        ensure!(owner_approved,"Reader ledger owner approval denied");
        host.host.verify_idle_actor(self.actor)?;
        let view=host.view(self.actor.logical)?;
        ensure!(owner_approved&&view.actor==Some(self.actor)&&matches!(view.phase,ResidentPhase::Attached|ResidentPhase::Detached)
            &&view.actual==Some(PhysicalPhase::Idle),"Reader ledger owner scope changed");
        if self.mode==DeviceJournalMode::CreateNew{
            // This runtime has already completed actual model turns but
            // no authoritative invoice/usage ledger exists yet. Do not
            // silently create a spendable balance from a reported hint.
            ensure!(budget.is_some_and(|b|b.logical==self.actor.logical&&b.known_prior.is_none()),
                "Actual prior Reader spend unverified; new ledger must be blocked");
        }
        self.review.approve(true,budget)
    }
}
