use crate::{types::*,snapshot::{self,ElementRecord},release::{Releaser,NativeLease}};
use anyhow::{anyhow,ensure,Result};
use std::{
    collections::{BTreeMap,BTreeSet},
    sync::{Arc,Mutex,mpsc,atomic::{AtomicBool,Ordering}},
    thread,
    time::{Duration,Instant},
};

const REVIEW_TTL:Duration=Duration::from_secs(120);
const DISCLOSURE_REVALIDATE_TIMEOUT:Duration=Duration::from_secs(3);
const SESSION_TTL:Duration=Duration::from_secs(30*60);
const MAX_TEXT_BYTES:usize=4096;
const MAX_SCROLL_DELTA:i32=1200;

struct Inner {
    id:String,
    backend:Arc<dyn CuaBackend>,
    busy:Arc<AtomicBool>,
    releaser:Option<Releaser>,
}
/// Retain the busy gate until the worker actually returns, including after
/// timeout. A stuck adapter cannot spawn an unbounded number of new workers.
struct Busy(Arc<AtomicBool>);
impl Busy {
    fn acquire(flag:&Arc<AtomicBool>)->Result<Self>{
        ensure!(flag.compare_exchange(false,true,Ordering::AcqRel,Ordering::Acquire).is_ok(),"CUA backend busy");
        Ok(Self(flag.clone()))
    }
}
impl Drop for Busy {
    fn drop(&mut self){self.0.store(false,Ordering::Release);}
}
impl Inner {
    fn bounded<T:Send+'static>(&self,ctx:CallContext,operation:impl FnOnce(&dyn CuaBackend,&CallContext)->Result<T>+Send+'static)->Result<T>{
        ctx.check()?;
        let busy=Busy::acquire(&self.busy)?;
        let worker_ctx=ctx.clone();
        let backend=self.backend.clone();
        let (tx,rx)=mpsc::sync_channel(1);
        thread::Builder::new().name("litshop-cua-owner".into()).spawn(move||{
            let result=worker_ctx.check().and_then(|_|operation(backend.as_ref(),&worker_ctx));
            // No further platform calls after releasing the gate. Dropping the
            // guard first allows the next call after a successful response.
            drop(busy);
            let _=tx.send(result);
        }).map_err(|_|anyhow!("CUA worker could not start"))?;
        loop {
            if let Err(err)=ctx.check(){ctx.cancel_local();return Err(err);}
            let wait=ctx.remaining().min(Duration::from_millis(20));
            match rx.recv_timeout(wait){
                Ok(result)=>{
                    if let Err(err)=ctx.check(){ctx.cancel_local();return Err(err);}
                    return result;
                }
                Err(mpsc::RecvTimeoutError::Timeout)=>continue,
                Err(mpsc::RecvTimeoutError::Disconnected)=>return Err(anyhow!("CUA worker ended without acknowledgement")),
            }
        }
    }
}
/// Backend registry/owner entrypoint. No method here is an ACP tool.
#[derive(Clone)]
pub struct CuaBroker { inner:Arc<Inner> }
struct Candidate {
    native:NativeLease,
    public:OwnerSurface,
}
pub struct OwnerDiscovery {
    broker:String,
    expires:Instant,
    capabilities:Capabilities,
    candidates:Vec<Candidate>,
}
impl OwnerDiscovery {
    pub fn capabilities(&self)->Capabilities{self.capabilities}
    pub fn surfaces(&self)->Vec<OwnerSurface>{self.candidates.iter().map(|c|c.public.clone()).collect()}
}
/// Exact one-shot owner review. No Clone or mutable wire representation.
pub struct SessionReview {
    broker:String,
    expires:Instant,
    native:NativeLease,
    preview:SessionPreview,
}
impl SessionReview {
    pub fn preview(&self)->&SessionPreview{&self.preview}
}
impl CuaBroker {
    pub fn new(backend:Arc<dyn CuaBackend>)->Self{
        let releaser=Releaser::new(backend.clone()).ok();
        Self{inner:Arc::new(Inner{id:snapshot::opaque_id(),backend,busy:Arc::new(AtomicBool::new(false)),releaser})}
    }
    /// Nonblocking adapter facts, not authorization. Default unavailable.
    pub fn capabilities(&self)->Capabilities{if self.inner.releaser.as_ref().is_some_and(Releaser::available){self.inner.backend.capabilities()}else{Capabilities::default()}}
    /// Explicit owner-only picker/discovery. Returns only opaque selection IDs;
    /// not suitable for exposing an OS-wide list to an agent.
    pub fn discover(&self,cancellation:Cancellation,timeout:Duration)->Result<OwnerDiscovery>{
        let ctx=CallContext::new(timeout,cancellation)?;
        let Some(releaser)=self.inner.releaser.clone()else{
            return Ok(OwnerDiscovery{broker:self.inner.id.clone(),expires:Instant::now()+REVIEW_TTL,capabilities:Capabilities::default(),candidates:vec![]});
        };
        let (caps,candidates)=self.inner.bounded(ctx.clone(),move|backend,ctx|{
            let caps=backend.capabilities();
            if !caps.any(){return Ok((caps,vec![]));}
            // Reserve cleanup space BEFORE the owner picker. An unresponsive
            // native resource cannot accumulate unlimited picker leases.
            let mut reservation=releaser.reserve(MAX_SURFACES)?;
            let candidates=backend.owner_surfaces(ctx).map_err(|_|anyhow!("CUA surface selection unavailable"))?;
            let too_many=candidates.len()>MAX_SURFACES;
            let mut keys=BTreeSet::new();
            let mut selected=Vec::with_capacity(candidates.len().min(MAX_SURFACES));
            let mut duplicate=false;
            for candidate in candidates {
                if !keys.insert(candidate.identity.as_str().to_owned()){duplicate=true;continue;}
                if selected.len()==MAX_SURFACES {
                    // Faulty trusted adapter exceeded its contract. Retire
                    // excess selections on this worker (never the caller).
                    backend.release_surface(&candidate.identity);continue;
                }
                selected.push(Candidate{native:reservation.lease(candidate.identity),public:OwnerSurface{id:snapshot::opaque_id(),label:candidate.label,application:candidate.application}});
            }
            ensure!(!too_many&&!duplicate,"CUA surface selection exceeds limit or duplicates a lease");
            ensure!(selected.iter().all(|c|snapshot::bounded_text(&c.public.label,512,true)&&snapshot::bounded_text(&c.public.application,256,false)),"Invalid CUA surface description");
            ctx.check()?;
            Ok((caps,selected))
        })?;
        ctx.check()?;
        Ok(OwnerDiscovery{broker:self.inner.id.clone(),expires:Instant::now()+REVIEW_TTL,capabilities:caps,candidates})
    }
    /// Consume exact discovery: the owner selects one surface and independent
    /// screenshot/tree/action ceilings. No action is approved by this choice.
    pub fn prepare_session(&self,discovery:OwnerDiscovery,selected_id:&str,grant:Grant)->Result<SessionReview>{
        ensure!(discovery.broker==self.inner.id&&Instant::now()<discovery.expires,"CUA surface review expired");
        ensure!(grant.any()&&discovery.capabilities.contains(grant),"CUA requested capability unavailable");
        ensure!(!grant.actions()||grant.element_tree,"CUA action ceiling requires selected element-tree access");
        let selected=discovery.candidates.into_iter().find(|c|c.public.id==selected_id).ok_or_else(||anyhow!("Unknown CUA surface selection"))?;
        Ok(SessionReview{broker:self.inner.id.clone(),expires:discovery.expires,native:selected.native,preview:SessionPreview{surface:selected.public,grant}})
    }
    /// Exact owner approval consumes the review. Approval never starts a
    /// process or action; revalidate selected surface at this boundary.
    pub fn approve_session(&self,review:SessionReview,approved:bool,cancellation:Cancellation,timeout:Duration)->Result<CuaSession>{
        ensure!(approved,"CUA session not approved");
        ensure!(review.broker==self.inner.id&&Instant::now()<review.expires,"CUA session review expired");
        let native=review.native.identity().clone();let grant=review.preview.grant;
        let until=review.expires;
        let ctx=CallContext::new(timeout,cancellation)?;
        self.inner.bounded(ctx.clone(),move|backend,ctx|{
            ensure!(Instant::now()<until&&backend.capabilities().contains(grant),"CUA session review changed");
            revalidate(backend,&native,ctx)
        })?;
        ctx.check()?;
        ensure!(Instant::now()<review.expires,"CUA session review expired");
        Ok(CuaSession{inner:self.inner.clone(),id:snapshot::opaque_id(),native:review.native,preview:review.preview,
            expires:Instant::now()+SESSION_TTL,revoked:Cancellation::new(),operation:Mutex::new(()),state:Mutex::new(State::default())})
    }
}
fn revalidate(backend:&dyn CuaBackend,identity:&SurfaceIdentity,ctx:&CallContext)->Result<()>{
    ctx.check()?;
    let actual=backend.validate_surface(identity,ctx).map_err(|_|anyhow!("Selected CUA surface unavailable"))?;
    ensure!(&actual==identity,"Selected CUA surface changed");
    ctx.check()
}
#[derive(Default)]
struct State {
    generation:u64,
    digest:Option<String>,
    elements:BTreeMap<String,ElementRecord>,
}
/// One owner-reviewed session. IDs are opaque, local and non-persistent. No
/// Clone: use a shared reference or Arc if the embedding UI needs one owner.
/// Revocation is irreversible and never waits for an unresponsive backend.
pub struct CuaSession {
    inner:Arc<Inner>,
    id:String,
    native:NativeLease,
    preview:SessionPreview,
    expires:Instant,
    revoked:Cancellation,
    operation:Mutex<()>,
    state:Mutex<State>,
}
/// One exact action proposal, distinct from the session grant. Consumed by
/// approve_action regardless of decision. It cannot be serialized or cloned.
pub struct ActionReview {
    expires:Instant,
    preview:ActionPreview,
    original:BackendElement,
    native_action:BackendAction,
}
impl ActionReview {
    pub fn preview(&self)->&ActionPreview{&self.preview}
}
/// Exact immutable owner-local disclosure review, consumed by approval. No
/// Serialize or Clone. Inspect pixels/text in the local owner UI first.
pub struct DisclosureReview {
    id:String,
    expires:Instant,
    snapshot:Snapshot,
}
impl DisclosureReview {
    pub fn id(&self)->&str{&self.id}
    pub fn preview(&self)->&Snapshot{&self.snapshot}
}
impl CuaSession {
    pub fn id(&self)->&str{&self.id}
    pub fn grant(&self)->Grant{self.preview.grant}
    pub fn revoke(&self){self.revoked.cancel();self.native.release();}
    pub fn is_live(&self)->bool{!self.revoked.is_cancelled()&&Instant::now()<self.expires&&self.inner.releaser.as_ref().is_some_and(Releaser::available)}
    fn check_live(&self)->Result<()>{
        ensure!(self.is_live(),"CUA session revoked or expired");
        Ok(())
    }
    fn context(&self,timeout:Duration,cancellation:Cancellation)->Result<CallContext>{
        self.check_live()?;
        ensure!(!timeout.is_zero()&&timeout<=MAX_CALL_TIME,"Invalid CUA deadline");
        let duration=timeout.min(self.expires.saturating_duration_since(Instant::now()));
        CallContext::with_revocation(duration,cancellation,Some(self.revoked.clone()))
    }
    fn invalidate_snapshot(&self)->Result<u64>{
        let mut state=self.state.lock().map_err(|_|anyhow!("CUA session state unavailable"))?;
        state.generation=state.generation.checked_add(1).ok_or_else(||anyhow!("CUA generation limit"))?;
        state.digest=None;state.elements.clear();Ok(state.generation)
    }
    /// A snapshot is scoped to the single approved surface. Prior element
    /// handles become stale even if the new read fails. No capture of desktop.
    pub fn snapshot(&self,request:SnapshotRequest,cancellation:Cancellation,timeout:Duration)->Result<Snapshot>{
        let _operation=self.operation.try_lock().map_err(|_|anyhow!("CUA session busy"))?;
        let ctx=self.context(timeout,cancellation)?;
        let grant=self.preview.grant;
        ensure!((request.screenshot||request.element_tree)&&(!request.screenshot||grant.screenshot)&&(!request.element_tree||grant.element_tree),
            "CUA snapshot not granted");
        let generation=self.invalidate_snapshot()?;
        let native=self.native.identity().clone();
        let result=self.inner.bounded(ctx.clone(),move|backend,ctx|{
            ensure!(backend.capabilities().contains(grant),"CUA capability changed");
            revalidate(backend,&native,ctx)?;
            let raw=backend.snapshot(&native,request,ctx).map_err(|_|anyhow!("CUA snapshot unavailable"))?;
            revalidate(backend,&native,ctx)?;
            snapshot::normalize(raw,request,grant,ctx)
        });
        let (screenshot,records)=match result{Ok(value)=>value,Err(error)=>{self.revoke();return Err(error);}};
        self.check_live()?;
        // Do not publish opaque element IDs from an expired/revoked snapshot.
        let elements=records.values().map(|r|r.public.clone()).collect::<Vec<_>>();
        let digest=snapshot::digest(&self.id,generation,&screenshot,&elements)?;
        let mut state=self.state.lock().map_err(|_|anyhow!("CUA session state unavailable"))?;
        self.check_live()?;
        if let Err(error)=ctx.check(){self.revoke();return Err(error);}
        ensure!(state.generation==generation,"CUA snapshot generation changed");
        state.elements=records;state.digest=Some(digest.clone());
        Ok(Snapshot{session_id:self.id.clone(),generation,digest,screenshot,elements})
    }
    /// Prepare exact owner-local snapshot review for separate disclosure. A
    /// caller receives no serializable DTO until explicit approval.
    pub fn prepare_disclosure(&self,snapshot:Snapshot)->Result<DisclosureReview>{
        self.check_live()?;
        let state=self.state.lock().map_err(|_|anyhow!("CUA session state unavailable"))?;
        ensure!(snapshot.session_id==self.id&&snapshot.generation==state.generation&&
            state.digest.as_deref()==Some(&snapshot.digest),"CUA disclosure snapshot stale or belongs to another session");
        Ok(DisclosureReview{id:snapshot::opaque_id(),expires:(Instant::now()+REVIEW_TTL).min(self.expires),snapshot})
    }
    /// A local captured review isn't a lasting permission to release bytes.
    /// Revalidate the exact selected native lease and current capability at
    /// disclosure time, not merely the broker's cached snapshot generation.
    /// Retain the existing owner API with a short bounded native deadline.
    pub fn approve_disclosure(&self,review:DisclosureReview,approved:bool,cancellation:Cancellation)->Result<DisclosedSnapshot>{
        self.approve_disclosure_with_timeout(review,approved,cancellation,DISCLOSURE_REVALIDATE_TIMEOUT)
    }
    /// Must run on the owner's background worker, like snapshot/action.
    /// Revalidation may check native liveness/permission only; no recapture,
    /// surface discovery, focus change, input, or OS permission prompt.
    pub fn approve_disclosure_with_timeout(&self,review:DisclosureReview,approved:bool,cancellation:Cancellation,timeout:Duration)->Result<DisclosedSnapshot>{
        ensure!(approved,"CUA disclosure not approved");
        let _operation=self.operation.try_lock().map_err(|_|anyhow!("CUA session busy"))?;
        self.check_live()?;
        ensure!(!timeout.is_zero()&&timeout<=MAX_CALL_TIME,"Invalid CUA deadline");
        ensure!(!cancellation.is_cancelled()&&Instant::now()<review.expires,"CUA disclosure review expired or cancelled");
        let snapshot=review.snapshot;
        // Reject wrong, stale or cancelled reviews before any backend call.
        {
            let state=self.state.lock().map_err(|_|anyhow!("CUA session state unavailable"))?;
            ensure!(snapshot.session_id==self.id&&snapshot.generation==state.generation&&
                state.digest.as_deref()==Some(&snapshot.digest),"CUA disclosure snapshot stale or belongs to another session");
        }
        let ctx=self.context(timeout.min(review.expires.saturating_duration_since(Instant::now())),cancellation)?;
        ctx.check()?;
        let native=self.native.identity().clone();let grant=self.preview.grant;
        let result=self.inner.bounded(ctx.clone(),move|backend,ctx|{
            ensure!(backend.capabilities().contains(grant),"CUA disclosure capability changed");
            revalidate(backend,&native,ctx)?;
            ensure!(backend.capabilities().contains(grant),"CUA disclosure capability changed");
            ctx.check()
        });
        if let Err(error)=result{
            // No serializable result can exist after a failed/late native
            // revalidation. Release the precise lease asynchronously; the
            // global busy guard is retained until the native worker returns.
            self.revoke();return Err(error);
        }
        let disclosed:Result<DisclosedSnapshot>=(||{
            self.check_live()?;ctx.check()?;
            ensure!(Instant::now()<review.expires,"CUA disclosure review expired");
            let state=self.state.lock().map_err(|_|anyhow!("CUA session state unavailable"))?;
            ensure!(snapshot.session_id==self.id&&snapshot.generation==state.generation&&
                state.digest.as_deref()==Some(&snapshot.digest),"CUA disclosure snapshot changed during revalidation");
            self.check_live()?;ctx.check()?;
            Ok(DisclosedSnapshot{disclosure_review_id:review.id,session_id:snapshot.session_id,generation:snapshot.generation,
                digest:snapshot.digest,screenshot:snapshot.screenshot,elements:snapshot.elements,data_is_untrusted:true})
        })();
        if disclosed.is_err(){self.revoke();}
        disclosed
    }
    /// Prepare one action against the latest exact captured accessibility
    /// snapshot. No effect and no approval merely by preparing this object.
    pub fn prepare_action(&self,generation:u64,action:ActionRequest)->Result<ActionReview>{
        self.check_live()?;
        let state=self.state.lock().map_err(|_|anyhow!("CUA session state unavailable"))?;
        ensure!(generation==state.generation,"CUA element selection stale");
        let digest=state.digest.clone().ok_or_else(||anyhow!("CUA element snapshot unavailable"))?;
        let target=state.elements.get(action.element_id()).ok_or_else(||anyhow!("Unknown CUA element selection"))?;
        ensure!(target.public.enabled,"CUA element is disabled");
        let key=target.native.key.clone();
        let native_action=match &action{
            ActionRequest::Click{..}=>{
                ensure!(self.preview.grant.element_click&&target.public.clickable,"CUA element click not granted");
                BackendAction::Click{key}
            }
            ActionRequest::SetText{text,..}=>{
                ensure!(self.preview.grant.element_set_text&&target.public.editable,"CUA text edit not granted");
                ensure!(snapshot::bounded_text(text,MAX_TEXT_BYTES,true),"CUA action text invalid or too long");
                BackendAction::SetText{key,text:text.clone()}
            }
            ActionRequest::Scroll{delta,..}=>{
                ensure!(self.preview.grant.element_scroll&&target.public.scrollable,"CUA element scroll not granted");
                ensure!(*delta!=0&&delta.unsigned_abs()<=MAX_SCROLL_DELTA as u32,"CUA scroll exceeds bound");
                BackendAction::Scroll{key,delta:*delta}
            }
        };
        Ok(ActionReview{expires:(Instant::now()+REVIEW_TTL).min(self.expires),original:target.native.clone(),native_action,
            preview:ActionPreview{review_id:snapshot::opaque_id(),session_id:self.id.clone(),generation,snapshot_digest:digest,
                surface:self.preview.surface.clone(),target:target.public.clone(),action}})
    }
    /// Owner reviews the exact immutable action preview separately from all
    /// read access. Revalidate current capability, selected surface and target
    /// description immediately before requesting the trusted native effect.
    /// Timeout/cancellation or lost acknowledgement after approval is
    /// conservative Uncertain and permanently revokes this session.
    pub fn approve_action(&self,review:ActionReview,approved:bool,cancellation:Cancellation,timeout:Duration)->Result<ActionOutcome>{
        if !approved{return Ok(ActionOutcome::Denied);}
        let _operation=self.operation.try_lock().map_err(|_|anyhow!("CUA session busy"))?;
        ensure!(!timeout.is_zero()&&timeout<=MAX_CALL_TIME,"Invalid CUA deadline");
        ensure!(review.preview.session_id==self.id&&Instant::now()<review.expires,"CUA action review expired or belongs to another session");
        let ctx=self.context(timeout.min(review.expires.saturating_duration_since(Instant::now())),cancellation)?;
        ctx.check()?;
        {
            let state=self.state.lock().map_err(|_|anyhow!("CUA session state unavailable"))?;
            ensure!(state.generation==review.preview.generation&&state.digest.as_deref()==Some(&review.preview.snapshot_digest)
                &&state.elements.get(review.preview.action.element_id()).is_some_and(|r|r.native==review.original),
                "CUA action review stale");
        }
        // An action can never reuse another review prepared from the same
        // snapshot, even if its outcome is Denied. Require new observation.
        self.invalidate_snapshot()?;
        let native=self.native.identity().clone();let grant=self.preview.grant;
        let result=self.inner.bounded(ctx.clone(),move|backend,ctx|{
            if ctx.check().is_err()||Instant::now()>=review.expires||!backend.capabilities().contains(grant)||revalidate(backend,&native,ctx).is_err(){
                return Ok(ActionOutcome::Denied);
            }
            let request=SnapshotRequest{screenshot:false,element_tree:true};
            let raw=match backend.snapshot(&native,request,ctx){Ok(v)=>v,Err(_)=>return Ok(ActionOutcome::Denied)};
            if raw.screenshot.is_some()||snapshot::validate_elements(&raw.elements).is_err()
                ||!raw.elements.iter().any(|e|e==&review.original)
                ||revalidate(backend,&native,ctx).is_err()||Instant::now()>=review.expires||ctx.check().is_err(){
                return Ok(ActionOutcome::Denied);
            }
            // The adapter must also resolve the same stable key and call
            // ctx.check at its actual native effect fence, not queue later.
            let outcome=backend.perform(&native,&review.native_action,ctx).unwrap_or(ActionOutcome::Uncertain);
            if ctx.check().is_err(){return Ok(ActionOutcome::Uncertain);}
            Ok(outcome)
        });
        let outcome=match result{
            Ok(value) if self.is_live()&&ctx.check().is_ok()=>value,
            _=>ActionOutcome::Uncertain,
        };
        if outcome==ActionOutcome::Uncertain {self.revoke();}
        Ok(outcome)
    }
}
impl Drop for CuaSession {
    fn drop(&mut self){self.revoke();}
}
