//! Native owner-to-LSP worker channel. No process creation, browser or
//! provider access. One actual already-open editor, bounded latest snapshot
//! and frame slots; worker drives the reviewed service on actual readiness.
use crate::{language_registry::{LanguageId,LanguageServerRegistry},service::{DiagnosticStatus,SemanticStatus,EditorFrame,EditorStamp,LspService,OwnedLspStdio,ServiceEvent},launch_reservation::EditorLaunchReservation,LspPhase,TextSnapshot};
use anyhow::{ensure,Context,Result};
use sha2::{Digest,Sha256};
use std::{path::{Path,PathBuf},sync::{Arc,Mutex,mpsc::{self,Receiver,SyncSender}},time::Duration};
use uuid::Uuid;

const MAX_BYTES:usize=2*1024*1024;
const MAX_LINES:usize=50_000;
const MAX_REVISION:u64=9_007_199_254_740_991;
fn digest(text:&str)->[u8;32]{Sha256::digest(text.as_bytes()).into()}
pub(crate) fn checked(text:&str)->Result<[u8;32]>{
    ensure!(text.len()<=MAX_BYTES,"LSP editor buffer exceeds budget");
    ensure!(TextSnapshot::from_text(text.to_owned())?.line_count()<=MAX_LINES,"LSP editor line budget exceeds limit");
    Ok(digest(text))
}
#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub enum WorkerStatus{Active,Closing,Retired,RetirementUncertain}
struct Snapshot{revision:u64,text:String}
pub struct DiagnosticDelivery{pub frame:EditorFrame,pub status:DiagnosticStatus}
pub struct SemanticDelivery{pub frame:EditorFrame,pub status:SemanticStatus}
pub enum EditorDelivery{Diagnostics(DiagnosticDelivery),SemanticTokens(SemanticDelivery)}
impl EditorDelivery{fn sequence(&self)->u64{match self{Self::Diagnostics(v)=>v.frame.sequence,Self::SemanticTokens(v)=>v.frame.sequence}}}
struct Mailbox{
    closed:bool,status:WorkerStatus,revision:u64,hash:[u8;32],
    latest:Option<Snapshot>,delivery:Option<DiagnosticDelivery>,semantic_delivery:Option<SemanticDelivery>,
}
/// Read-only identity-bound lifetime observation of the existing actual
/// owner mailbox. Keeping this after dropping the edit port grants no
/// document, process, or launch authority. Busy/poisoned is unknown, never
/// an observed physical retirement.
#[derive(Clone)]
pub struct EditorRetirementWatch{key:Uuid,document:Uuid,epoch:Uuid,shared:Arc<Mutex<Mailbox>>}
impl EditorRetirementWatch{
    pub fn key(&self)->Uuid{self.key}
    pub fn document(&self)->Uuid{self.document}
    pub fn epoch(&self)->Uuid{self.epoch}
    pub fn status(&self)->Option<WorkerStatus>{self.shared.try_lock().ok().map(|m|m.status)}
    pub fn confirmed(&self)->bool{self.status()==Some(WorkerStatus::Retired)}
    fn same_generation(&self,other:&Self)->bool{
        self.key==other.key&&self.document==other.document&&self.epoch==other.epoch&&Arc::ptr_eq(&self.shared,&other.shared)
    }
}
/// Native owner reattachment fence only. This observes real retirement;
/// even an empty fence is not process permission, backend availability or
/// launch admission. A future launch owner must separately reserve a slot
/// before spawning. Saturation is permanently closed, not silent eviction
/// of a live or uncertain worker to make room for a new one.
#[derive(Default)]
pub struct EditorRetirementFence{pending:Vec<EditorRetirementWatch>,overflowed:bool}
impl EditorRetirementFence{
    const MAX_PENDING:usize=4;
    pub fn track(&mut self,watch:EditorRetirementWatch){
        self.pending.retain(|w|!w.confirmed());
        if watch.confirmed()||self.pending.iter().any(|w|w.same_generation(&watch)){return;}
        if self.pending.len()>=Self::MAX_PENDING{self.overflowed=true;return;}
        self.pending.push(watch);
    }
    /// Only means no observed outstanding retirement fence. An actual
    /// reviewed, supported launch backend is still mandatory.
    pub fn clear_to_review(&self)->bool{!self.overflowed&&self.pending.iter().all(EditorRetirementWatch::confirmed)}
}
/// Native UI endpoint. A unique owner lease and exact local selected path
/// are not serialized into any remote protocol.
pub struct EditorPort{
    key:Uuid,document:Uuid,epoch:Uuid,path:PathBuf,language:LanguageId,launch_id:Uuid,source_identity:(u64,u64),shared:Arc<Mutex<Mailbox>>,
    wake:SyncSender<()>,last_sequence:u64,last_semantic_sequence:u64,
}
impl EditorPort{
    pub fn key(&self)->Uuid{self.key}
    pub fn retirement_watch(&self)->EditorRetirementWatch{
        EditorRetirementWatch{key:self.key,document:self.document,epoch:self.epoch,shared:self.shared.clone()}
    }
    /// The actual reviewed didOpen language is part of the native lease,
    /// not inferred from a server label or an ambiguous filename.
    pub fn language(&self)->LanguageId{self.language}
    pub(crate) fn matches_launch_identity(&self,approval:Uuid,document:Uuid,path:&Path,language:LanguageId,physical:(u64,u64))->bool{
        self.launch_id==approval&&self.document==document&&self.path==path&&self.language==language&&self.source_identity==physical
    }
    pub(crate) fn matches_launch_text(&self,hash:[u8;32])->bool{
        self.shared.try_lock().is_ok_and(|m|!m.closed&&m.status==WorkerStatus::Active&&m.hash==hash)
    }
    pub fn matches_owner(&self,document:Uuid,path:&Path,language:LanguageId,text:&str)->bool{
        document==self.document&&path==self.path&&language==self.language&&text.len()<=MAX_BYTES
            &&self.shared.lock().is_ok_and(|m|!m.closed&&m.status==WorkerStatus::Active&&m.hash==digest(text))
    }
    pub fn status(&self)->WorkerStatus{
        self.shared.lock().map(|m|m.status).unwrap_or(WorkerStatus::RetirementUncertain)
    }
    pub fn update_pending(&self)->bool{
        self.shared.lock().map(|m|m.delivery.is_some()||m.semantic_delivery.is_some()).unwrap_or(false)
    }
    /// Latest-only edit mailbox. No unbounded keystroke queue, blocking
    /// write, fake version or automatic process start on the GUI thread.
    pub fn submit_text(&mut self,text:String)->Result<bool>{
        let hash=checked(&text)?;
        let mut m=self.shared.lock().map_err(|_|anyhow::anyhow!("LSP editor owner mailbox unavailable"))?;
        ensure!(!m.closed&&m.status==WorkerStatus::Active,"LSP editor owner already closed");
        if hash==m.hash{return Ok(false)}
        let revision=m.revision.checked_add(1).filter(|r|*r<=MAX_REVISION).context("Editor revision exhausted")?;
        m.revision=revision;m.hash=hash;m.delivery=None;m.semantic_delivery=None;
        m.latest=Some(Snapshot{revision,text});drop(m);
        // Full means a wake is already pending, not a lost edit.
        match self.wake.try_send(()){Ok(())|Err(mpsc::TrySendError::Full(()))=>Ok(true),
            Err(mpsc::TrySendError::Disconnected(()))=>anyhow::bail!("LSP owner worker disconnected")}
    }
    /// Recheck actual current native text even before a queued change
    /// callback. This is the only path for a worker frame to reach UI.
    pub fn take_current(&mut self,actual_text:&str)->Option<DiagnosticDelivery>{
        let mut m=self.shared.lock().ok()?;
        if m.closed||m.status!=WorkerStatus::Active{return None}
        let delivery=m.delivery.take()?;
        let frame=&delivery.frame;
        if actual_text.len()>MAX_BYTES||digest(actual_text)!=m.hash||frame.stamp.document_id!=self.document
            ||frame.stamp.server_epoch!=self.epoch||frame.stamp.revision!=m.revision||frame.sequence<=self.last_sequence{return None}
        self.last_sequence=frame.sequence;Some(delivery)
    }
    /// Take both independent latest slots atomically, in actual global
    /// service sequence order. Native Projection uses a single sequence;
    /// concurrent producer cannot invert diagnostics and semantic frames.
    pub fn take_updates(&mut self,actual_text:&str)->Vec<EditorDelivery>{
        let Ok(mut m)=self.shared.lock()else{return vec![]};
        if m.closed||m.status!=WorkerStatus::Active{return vec![]}
        let current=actual_text.len()<=MAX_BYTES&&digest(actual_text)==m.hash;
        let mut out=Vec::with_capacity(2);
        if let Some(d)=m.delivery.take(){
            let frame=&d.frame;
            if current&&frame.stamp.document_id==self.document&&frame.stamp.server_epoch==self.epoch
                &&frame.stamp.revision==m.revision&&frame.sequence>self.last_sequence{
                self.last_sequence=frame.sequence;out.push(EditorDelivery::Diagnostics(d));
            }
        }
        if let Some(d)=m.semantic_delivery.take(){
            let frame=&d.frame;
            if current&&frame.stamp.document_id==self.document&&frame.stamp.server_epoch==self.epoch
                &&frame.stamp.revision==m.revision&&frame.sequence>self.last_semantic_sequence{
                self.last_semantic_sequence=frame.sequence;out.push(EditorDelivery::SemanticTokens(d));
            }
        }
        out.sort_by_key(EditorDelivery::sequence);out
    }
    /// Closing a tab/encoding generation/source relocation takes precedence
    /// over a pending buffer edit and clears all unpublished projections.
    pub fn close(&mut self){
        if let Ok(mut m)=self.shared.lock(){
            m.closed=true;m.latest=None;m.delivery=None;m.semantic_delivery=None;
            if m.status==WorkerStatus::Active{m.status=WorkerStatus::Closing;}
        }
        let _=self.wake.try_send(());
    }
}
impl Drop for EditorPort{fn drop(&mut self){self.close();}}

pub struct EditorWorker<T:OwnedLspStdio>{
    service:LspService<T>,stamp:EditorStamp,text:String,shared:Arc<Mutex<Mailbox>>,
    wake:Receiver<()>,closing:bool,retired:bool,
}
impl<T:OwnedLspStdio> EditorWorker<T>{
    /// Only succeeds after actual negotiated initialize and real didOpen.
    /// The prior reviewed stdio owner is consumed; there is no disconnected
    /// UI port that pretends to have diagnostic capability.
    pub fn attach(mut service:LspService<T>,registry:&LanguageServerRegistry,document:Uuid,path:&Path,revision:u64,text:String)->Result<(Self,EditorPort)>{
        let attached=(||->Result<([u8;32],EditorStamp,(u64,u64))>{
            ensure!(service.phase()==LspPhase::Ready,"LSP owner must initialize actual stdio first");
            let hash=checked(&text)?;
            let stamp=service.open_document(registry,document,path,revision,text.clone())?;
            let physical=service.document_identity(&stamp)?;
            Ok((hash,stamp,physical))
        })();
        let (hash,stamp,physical)=match attached{
            Ok(value)=>value,
            Err(error)=>{
                if service.retire().is_err(){anyhow::bail!("Editor admission rejected; actual process retirement uncertain")}
                return Err(error)
            }
        };
        Ok(Self::from_attached(service,stamp,path.to_owned(),physical,hash,text))
    }
    /// Production-neutral native handoff foundation. The service is already
    /// actually initialized by an independently permitted owned backend.
    /// Only the reservation's held source may reach the real didOpen, and
    /// an invalidated pre-write reservation requests exact service retire.
    /// Caller still consumes the actual returned port through bind_actual_port
    /// before delivering it to the native editor.
    pub fn attach_reserved(mut service:LspService<T>,registry:&LanguageServerRegistry,reservation:&mut EditorLaunchReservation,revision:u64,text:String)->Result<(Self,EditorPort)>{
        if !reservation.matches_service(&service){
            service.retire()?;anyhow::bail!("Actual service does not belong to reserved editor launch");
        }
        let opened=(||->Result<(EditorStamp,PathBuf,(u64,u64),[u8;32])>{
            ensure!(service.phase()==LspPhase::Ready,"LSP owner must initialize actual stdio first");
            let (document,file,hash)=reservation.document_for_service(&service,&text)?;
            let path=file.path().to_owned();let physical=file.identity();
            let stamp=service.open_reserved_document(registry,document,file,revision,text.clone(),&||reservation.starting())?;
            Ok((stamp,path,physical,hash))
        })();
        let (stamp,path,physical,hash)=match opened{
            Ok(v)=>v,Err(error)=>{reservation.retire_unattached(&mut service)?;return Err(error)}
        };
        Ok(Self::from_attached(service,stamp,path,physical,hash,text))
    }
    fn from_attached(service:LspService<T>,stamp:EditorStamp,path:PathBuf,physical:(u64,u64),hash:[u8;32],text:String)->(Self,EditorPort){
        let shared=Arc::new(Mutex::new(Mailbox{closed:false,status:WorkerStatus::Active,revision:stamp.revision,hash,latest:None,delivery:None,semantic_delivery:None}));
        let (tx,rx)=mpsc::sync_channel(1);
        let port=EditorPort{key:Uuid::new_v4(),document:stamp.document_id,epoch:stamp.server_epoch,path,language:service.language(),launch_id:service.launch_id(),source_identity:physical,shared:shared.clone(),wake:tx,last_sequence:0,last_semantic_sequence:0};
        (Self{service,stamp,text,shared,wake:rx,closing:false,retired:false},port)
    }
    pub fn phase(&self)->LspPhase{self.service.phase()}
    /// External native worker can wait for command readiness when its own
    /// transport has no receive-ready event. No timeout is an LSP result.
    pub fn wait_for_command(&self,timeout:Duration)->bool{
        self.wake.recv_timeout(timeout).is_ok()
    }
    /// Process only the newest submitted owner snapshot. Call on native
    /// worker when woken, never from paint. Underlying transport owns actual
    /// read readiness/deadlines; no blocking receive hidden in this method.
    pub fn commands(&mut self,registry:&LanguageServerRegistry)->Result<()>{
        if self.retired{return Ok(())}
        let _=self.wake.try_recv();
        let (closed,next) = {
            let mut m=self.shared.lock().map_err(|_|anyhow::anyhow!("LSP owner mailbox unavailable"))?;
            (m.closed,m.latest.take())
        };
        if closed{
            if self.closing{return Ok(())}
            self.closing=true;
            if self.service.phase()==LspPhase::Ready{
                if let Err(error)=self.service.shutdown(registry){return self.failed(error)}
                return Ok(())
            }
            return self.retire()
        }
        if self.closing{return Ok(())}
        if let Some(next)=next{
            if next.revision<=self.stamp.revision{return Ok(())}
            // Taking the latest snapshot is not permission to transmit it
            // after a newer edit/close. The service checks this same mailbox
            // at actual didChange writer admission, without holding its
            // mutex during physical reads, cancellation, frame preparation
            // or the writer itself. A rejected old snapshot is not requeued.
            let shared=self.shared.clone();let revision=next.revision;let hash=digest(&next.text);
            let current=||shared.lock().is_ok_and(|m|!m.closed&&m.status==WorkerStatus::Active&&m.revision==revision&&m.hash==hash);
            match self.service.change_document_guarded(registry,&self.stamp,revision,next.text.clone(),&current){
                Ok(Some(stamp))=>{self.stamp=stamp;self.text=next.text;}
                Ok(None)=>{}, // next actual owner edit/close remains in mailbox
                Err(error)=>return self.failed(error),
            }
        }
        Ok(())
    }
    fn current_owner_snapshot(&self)->bool{
        let hash=digest(&self.text);
        self.shared.lock().is_ok_and(|m|!m.closed&&m.status==WorkerStatus::Active
            &&m.revision==self.stamp.revision&&m.hash==hash)
    }
    /// Actual request only on negotiated pull and still-current owner
    /// snapshot; no automatic pull or fabricated result for versionless push.
    pub fn request_diagnostics(&mut self,registry:&LanguageServerRegistry)->Result<crate::RpcId>{
        self.commands(registry)?;
        ensure!(!self.closing&&!self.retired&&self.current_owner_snapshot(),"Editor owner changed or worker closing");
        match self.service.request_diagnostics(registry,&self.stamp){
            Err(error) if self.service.phase()==LspPhase::Failed=>{self.failed(error)?;unreachable!()},
            result=>result,
        }
    }
    /// An explicit owner worker request; actual full/delta negotiation is
    /// checked by the service. No syntax grammar or automatic server call.
    pub fn request_semantic_tokens(&mut self,registry:&LanguageServerRegistry)->Result<crate::RpcId>{
        self.commands(registry)?;
        ensure!(!self.closing&&!self.retired&&self.current_owner_snapshot(),"Editor owner changed or worker closing");
        match self.service.request_semantic_tokens(registry,&self.stamp){
            Err(error) if self.service.phase()==LspPhase::Failed=>{self.failed(error)?;unreachable!()},
            result=>result,
        }
    }
    /// Call only when native stdio has actual read readiness. Publish exact
    /// editor DTO through the private slot, never raw URI/text.
    pub fn receive(&mut self,registry:&LanguageServerRegistry)->Result<ServiceEvent>{
        ensure!(!self.retired,"Editor worker retired");
        let event=match self.service.receive(registry){Ok(event)=>event,Err(error)=>{self.failed(error)?;unreachable!()}};
        match &event{
            ServiceEvent::DiagnosticsUpdated(stamp) if stamp==&self.stamp&&!self.closing=>{
                let observed=self.service.current_diagnostics(registry,stamp,&self.text)
                    .map(|view|view.and_then(|view|view.frame.map(|frame|DiagnosticDelivery{frame:frame.clone(),status:view.status})));
                let observed=match observed{Ok(value)=>value,Err(error)=>{self.failed(error)?;unreachable!()}};
                if let Some(delivery)=observed{
                    let mut m=self.shared.lock().map_err(|_|anyhow::anyhow!("LSP owner mailbox unavailable"))?;
                    if !m.closed&&m.status==WorkerStatus::Active&&m.revision==stamp.revision&&m.hash==digest(&self.text){
                        m.delivery=Some(delivery);
                    }
                }
            },
            ServiceEvent::SemanticTokensUpdated(stamp) if stamp==&self.stamp&&!self.closing=>{
                let observed=self.service.current_semantic_tokens(registry,stamp,&self.text)
                    .map(|view|view.and_then(|view|view.frame.map(|frame|SemanticDelivery{frame:frame.clone(),status:view.status})));
                let observed=match observed{Ok(value)=>value,Err(error)=>{self.failed(error)?;unreachable!()}};
                if let Some(delivery)=observed{
                    let mut m=self.shared.lock().map_err(|_|anyhow::anyhow!("LSP owner mailbox unavailable"))?;
                    if !m.closed&&m.status==WorkerStatus::Active&&m.revision==stamp.revision&&m.hash==digest(&self.text){
                        m.semantic_delivery=Some(delivery);
                    }
                }
            },
            ServiceEvent::Shutdown if self.closing=>{
                if let Err(error)=self.service.exit(registry){self.failed(error)?;unreachable!()}
                self.retire()?;
            },
            ServiceEvent::Failed=>self.retire()?,
            _=>{}
        }
        Ok(event)
    }
    fn failed(&mut self,error:anyhow::Error)->Result<()>{
        if self.retire().is_err(){anyhow::bail!("Language service failed; actual worker retirement uncertain")}
        Err(error)
    }
    /// Retry explicit native retire after any uncertain result. No replay
    /// of source or requests. Only actual backend success marks Retired.
    pub fn retire(&mut self)->Result<()>{
        if self.retired{return Ok(())}
        let result=self.service.retire();
        if let Ok(mut m)=self.shared.lock(){
            m.closed=true;m.latest=None;m.delivery=None;m.semantic_delivery=None;
            m.status=if result.is_ok(){WorkerStatus::Retired}else{WorkerStatus::RetirementUncertain};
        }
        if result.is_ok(){self.retired=true;}
        result
    }
}
impl<T:OwnedLspStdio> Drop for EditorWorker<T>{
    fn drop(&mut self){
        if self.retired{return}
        // Transport Drop still owns cleanup; a dropped owner does not
        // manufacture an actual process reap receipt.
        if let Ok(mut m)=self.shared.lock(){
            m.closed=true;m.latest=None;m.delivery=None;m.semantic_delivery=None;m.status=WorkerStatus::RetirementUncertain;
        }
    }
}

#[cfg(test)]
mod retirement_tests{
    use super::*;
    fn watch(status:WorkerStatus)->EditorRetirementWatch{
        EditorRetirementWatch{key:Uuid::new_v4(),document:Uuid::new_v4(),epoch:Uuid::new_v4(),shared:Arc::new(Mutex::new(Mailbox{
            closed:status!=WorkerStatus::Active,status,revision:1,hash:digest("source"),latest:None,delivery:None,semantic_delivery:None}))}
    }
    #[test]
    fn retirement_fence_deduplicates_actual_identity_and_refuses_busy_uncertain_or_poisoned(){
        // Synthetic mailbox states isolate the fence, not real process
        // retirement. The actual process proof lives in owned_stdio_driver.
        let a=watch(WorkerStatus::Closing);let mut fence=EditorRetirementFence::default();
        fence.track(a.clone());fence.track(a.clone());assert_eq!(fence.pending.len(),1);assert!(!fence.clear_to_review());
        {let mut held=a.shared.lock().unwrap();held.status=WorkerStatus::Retired;assert_eq!(a.status(),None);assert!(!fence.clear_to_review());}
        assert!(a.confirmed()&&fence.clear_to_review());
        let b=watch(WorkerStatus::RetirementUncertain);fence.track(b.clone());assert!(!fence.clear_to_review());
        let poison=std::panic::catch_unwind(||{let _held=b.shared.lock().unwrap();panic!("controlled mailbox poison")});assert!(poison.is_err());
        assert_eq!(b.status(),None);assert!(!fence.clear_to_review());
    }
    #[test]
    fn retirement_fence_overflow_cannot_masquerade_as_new_launch_availability(){
        let mut fence=EditorRetirementFence::default();let mut watches=vec![];
        for _ in 0..=EditorRetirementFence::MAX_PENDING{let w=watch(WorkerStatus::Closing);fence.track(w.clone());watches.push(w);}
        assert!(fence.overflowed&&!fence.clear_to_review());assert_eq!(fence.pending.len(),EditorRetirementFence::MAX_PENDING);
        for w in watches{w.shared.lock().unwrap().status=WorkerStatus::Retired;}
        assert!(!fence.clear_to_review(),"Untracked overflow is never silently released");
    }
}
