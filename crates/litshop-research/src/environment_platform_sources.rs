//! Background, bounded host metadata refresh. The session receives only the
//! typed redacted projection and never waits for probes or acquires a new
//! workspace lease. Metrics and discovery are not tool grants.
use super::*;
use crate::{
    environment_awareness::HostMetadata,
    workspace_resources::{Sampler,ResourceSnapshot},
};
use serde_json::{json,Value};

#[derive(Default)]
struct SharedResource { sampler:Sampler, last:Option<(Instant,ResourceSnapshot)> }
static RESOURCE:OnceLock<Mutex<SharedResource>>=OnceLock::new();
static PLATFORM_ACTIVE:AtomicUsize=AtomicUsize::new(0);
const RESOURCE_TTL:Duration=Duration::from_secs(15);
const TOOLS_TTL:Duration=Duration::from_secs(90);
const DISCOVERY_INTERVAL:Duration=Duration::from_secs(30);

#[derive(Default)]
struct State{
    running:bool,
    attempted:Option<Instant>,
    resource:Option<(Instant,HostMetadata)>,
    python:Option<(Instant,HostMetadata)>,
    toolchains:Option<(Instant,HostMetadata)>,
    cleanup:Option<(Instant,HostMetadata)>,
    tool_attempt:Option<Instant>,
}
struct Permit(Arc<Mutex<State>>);
impl Drop for Permit{
    fn drop(&mut self){
        if let Ok(mut s)=self.0.lock(){s.running=false}
        PLATFORM_ACTIVE.fetch_sub(1,Ordering::AcqRel);
    }
}

/// Session-specific workspace observations; host CPU/RAM cache and native
/// discovery providers are process-shared. A canceled old session cannot
/// update a new actor's state.
pub(super) struct PlatformRefresh{
    state:Arc<Mutex<State>>,
    pub(super) workspace:bool,
}
fn checked(kind:SourceKind,mut value:Value)->HostMetadata{
    // Registered environment metadata may have an owner-local absolute
    // display path. The agent gets a logical locator and safe public system
    // path only; preserve remaining version/origin metadata when redacting.
    fn redact_paths(value:&mut Value){
        match value{
            Value::Object(rows)=>for(k,v)in rows{
                if matches!(k.as_str(),"path"|"environment_path"|"executable_path"){
                    if let Some(s)=v.as_str(){
                        let absolute=s.starts_with(['/','~'])||s.contains('\\')||s.as_bytes().get(1)==Some(&b':');
                        if absolute&&!matches!(s,"/usr/bin"|"/usr/bin/python3"){*v=json!("device-path-redacted");}
                    }
                }else{redact_paths(v)}
            },
            Value::Array(rows)=>for v in rows{redact_paths(v)},
            _=>{}
        }
    }
    if matches!(kind,SourceKind::PythonEnvironment|SourceKind::NativeToolchains){redact_paths(&mut value)}
    HostMetadata::checked(kind,value).unwrap_or_else(|_|HostMetadata::unavailable(kind,"metadata_unavailable"))
}
fn current_sample(guard:&dyn Fn()->bool)->Option<ResourceSnapshot>{
    let mut state=RESOURCE.get_or_init(Default::default).try_lock().ok()?;
    let now=Instant::now();
    if let Some((t,last))=&state.last{
        if now.saturating_duration_since(*t)<Duration::from_secs(2){return Some(last.clone())}
    }
    let sample=state.sampler.sample(None,guard)?;
    state.last=Some((now,sample.clone()));
    Some(sample)
}
fn acquire_permit()->bool{
    let mut active=PLATFORM_ACTIVE.load(Ordering::Acquire);
    loop {
        if active>=2{return false}
        match PLATFORM_ACTIVE.compare_exchange_weak(active,active+1,Ordering::AcqRel,Ordering::Acquire){
            Ok(_)=>return true,Err(actual)=>active=actual,
        }
    }
}
impl PlatformRefresh{
    pub(super) fn new(workspace:bool)->Self{Self{state:Arc::new(Mutex::new(State::default())),workspace}}
    pub(super) fn kinds(&self)->impl Iterator<Item=(SourceKind,DisplayMode)>{
        [
            Some((SourceKind::Resources,DisplayMode::Continuous)),
            Some((SourceKind::PythonEnvironment,DisplayMode::Delta)),
            Some((SourceKind::NativeToolchains,DisplayMode::Delta)),
            self.workspace.then_some((SourceKind::CleanupAdvice,DisplayMode::Delta)),
        ].into_iter().flatten()
    }
    pub(super) fn schedule(&self,lease:&Arc<ResearchSessionLease>,paths:Vec<String>){
        let weak=Arc::downgrade(lease);let guard_lease=weak.clone();
        self.schedule_inner(Some(weak),Arc::new(move||guard_lease.upgrade().is_some_and(|l|l.is_live())),paths)
    }
    /// Main coordinator has its own exact launch authority, no combined
    /// workspace lease. Only coarse host resources/system metadata.
    pub(super) fn schedule_host(&self,guard:litshop_plugins::acp::OwnedTurnGuard){
        if !self.workspace{self.schedule_inner(None,guard,vec![])}
    }
    fn schedule_inner(&self,weak:Option<Weak<ResearchSessionLease>>,actor_guard:litshop_plugins::acp::OwnedTurnGuard,paths:Vec<String>){
        let Ok(mut state)=self.state.lock()else{return};
        if state.running||state.attempted.is_some_and(|t|t.elapsed()<Duration::from_secs(1))||!acquire_permit(){return}
        state.running=true;state.attempted=Some(Instant::now());
        let detect=state.tool_attempt.is_none_or(|t|t.elapsed()>=DISCOVERY_INTERVAL);
        if detect{state.tool_attempt=Some(Instant::now());}
        drop(state);
        let permit=Permit(self.state.clone());let workspace=self.workspace;
        // No join in the prompt path; RAII releases the capacity on spawn failure,
        // cancellation or unwinding. Each provider has its own bounded probe contract.
        let _=std::thread::Builder::new().name("litshop-host-environment".into()).spawn(move||{
            let _permit=permit;
            let lease=match weak{Some(weak)=>match weak.upgrade(){Some(l)=>Some(l),None=>return},None=>None};
            let deadline=Instant::now()+Duration::from_secs(20);
            let guard=||Instant::now()<deadline&&actor_guard();
            let authorized=||guard()&&lease.as_ref().is_none_or(|l|l.authorized());
            if !authorized(){return}
            let disk=if workspace{lease.as_ref().and_then(|l|l.workspace_disk_sample())}else{None};
            if !guard(){return}
            let mut resource=current_sample(&guard);
            let low=disk.as_ref().map(|d|d.low_space);
            let projection=if let Some(sample)=resource.as_mut(){
                sample.disk=disk.clone();
                let mut value=sample.projection();
                // Low-space boolean remains continuous; the actual repetitive
                // warning belongs only in the delta cleanup source.
                if let Some(map)=value.as_object_mut(){map.remove("disk_notice");}
                value
            }else{
                json!({"status":"sampling_pending","cpu_percent":null,"memory":null,"disk":disk})
            };
            if authorized(){
                if let Ok(mut s)=_permit.0.lock(){s.resource=Some((Instant::now(),checked(SourceKind::Resources,projection)));}
            }else{return}
            if workspace&&guard(){
                let hint=match low{
                    Some(true)=>{
                        let candidates=if paths.is_empty(){Vec::new()}else{
                            lease.as_ref().and_then(|l|l.cleanup_advice(&paths,&guard).ok()).unwrap_or_default()
                        };
                        // Only already-known project-relative temp paths and
                        // exact measured size; omit hashes, internal receipts,
                        // capabilities and any claimed reclaimable disk bytes.
                        let items=candidates.iter().take(4).map(|c|json!({"path":c.path,"size":c.size})).collect::<Vec<_>>();
                        json!({"status":"low_space","recommendation":"Inspect and clean only unneeded temporary files within the current research workspace. No files were deleted.","candidates":items})
                    },
                    Some(false)=>json!({"status":"normal"}),
                    None=>json!({"status":"unavailable"}),
                };
                if authorized(){if let Ok(mut s)=_permit.0.lock(){s.cleanup=Some((Instant::now(),checked(SourceKind::CleanupAdvice,hint)));}}
            }
            if !detect||!guard(){return}
            let path=if workspace{lease.as_ref().and_then(|l|l.environment_workspace_root().ok().flatten())}else{None};
            // The providers implement shared cache and only read allowed
            // metadata; no project code is executed. They receive host-reviewed
            // workspace path (or None), not model input.
            let python=crate::python_environment::observe_python_environment(path).projection();
            if authorized(){if let Ok(mut s)=_permit.0.lock(){s.python=Some((Instant::now(),checked(SourceKind::PythonEnvironment,python)));}}
            if !guard(){return}
            let toolchains=crate::toolchain_awareness::observe_toolchains(path).projection();
            if authorized(){if let Ok(mut s)=_permit.0.lock(){s.toolchains=Some((Instant::now(),checked(SourceKind::NativeToolchains,toolchains)));}}
        });
    }
    /// Snapshot a recently published result without waiting on provider
    /// work. No sampled time is fabricated. Expired data is replaced by
    /// "unavailable", clearing any stale tool or resource fields.
    pub(super) fn metadata(&self)->Vec<HostMetadata>{
        let Ok(s)=self.state.lock()else{return self.kinds().map(|(k,_)|HostMetadata::unavailable(k,"unavailable")).collect()};
        let recent=|kind:SourceKind,v:&Option<(Instant,HostMetadata)>,ttl:Duration|
            match v{Some((at,metadata)) if at.elapsed()<ttl=>metadata.clone(),
                Some(_)=>HostMetadata::unavailable(kind,"stale"),None=>HostMetadata::unavailable(kind,"sampling_pending")};
        let mut rows=vec![recent(SourceKind::Resources,&s.resource,RESOURCE_TTL),
            recent(SourceKind::PythonEnvironment,&s.python,TOOLS_TTL),
            recent(SourceKind::NativeToolchains,&s.toolchains,TOOLS_TTL)];
        if self.workspace{rows.push(recent(SourceKind::CleanupAdvice,&s.cleanup,RESOURCE_TTL));}
        rows
    }
}
