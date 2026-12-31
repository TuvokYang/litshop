//! Explicit private native owner-stdio adapter. The browser fixture uses a
//! different capability and methods. No RPC request contains approval;
//! reverse native host decisions are required for each exact action.

use crate::{independent_agent_owner_runtime::{IndependentAgentOwnerRuntime,IndependentLaunchReview,OwnerAgentAction,OwnerAgentOutcome,OwnerAgentPhase,OwnerAgentView},roots::RootBinding,*};
use anyhow::Result;
use litshop_plugins::{acp::AcpAuthMethod,agent_profiles::{AgentProfile,AgentRegistry,ConfigValue},execution_result_guard::ResultGuard};
use prost::Message;
use sha2::{Digest,Sha256};
use std::{collections::{BTreeMap,BTreeSet},path::Path,sync::{atomic::{AtomicBool,Ordering},mpsc,Arc},time::{Duration,Instant}};
use uuid::Uuid;

type Wire<T>=std::result::Result<T,RpcError>;
pub(crate) const MAX_NATIVE_PROMPT:usize=MAX_FRAME_BYTES-64*1024;
const AUTH_TIMEOUT:Duration=Duration::from_secs(60);
fn unavailable()->RpcError{RpcError::new(-32140,"Native independent Agent owner lane unavailable")}
fn stale()->RpcError{RpcError::new(-32141,"Native independent Agent view, profile or workspace changed; reload")}
fn denied()->RpcError{RpcError::new(-32142,"Exact native owner review denied or unavailable")}
fn invalid()->RpcError{RpcError::new(-32602,"Invalid native independent Agent request")}
pub(crate) fn uuid(s:&str)->bool{Uuid::parse_str(s).is_ok_and(|u|u.get_version_num()==4&&u.to_string()==s)}
fn new_id()->String{Uuid::new_v4().to_string()}
fn digest(m:&impl Message)->String{format!("{:x}",Sha256::digest(m.encode_to_vec()))}
fn sha(s:&str)->bool{s.len()==64&&s.bytes().all(|b|b.is_ascii_digit()||matches!(b,b'a'..=b'f'))}
fn safe(s:&str,cap:usize)->bool{!s.trim().is_empty()&&s.len()<=cap&&!s.chars().any(char::is_control)}
fn bounded_text(s:&str,cap:usize)->bool{!s.trim().is_empty()&&s.len()<=cap&&!s.chars().any(|c|c.is_control()&&!matches!(c,'\n'|'\r'|'\t'))}
fn phase(v:OwnerAgentPhase)->i32{(match v{
    OwnerAgentPhase::Disconnected=>IndependentAgentPhase::Disconnected,OwnerAgentPhase::Opening=>IndependentAgentPhase::Opening,OwnerAgentPhase::Ready=>IndependentAgentPhase::Ready,OwnerAgentPhase::Running=>IndependentAgentPhase::Running,OwnerAgentPhase::Closing=>IndependentAgentPhase::Closing,OwnerAgentPhase::Closed=>IndependentAgentPhase::Closed,OwnerAgentPhase::Failed=>IndependentAgentPhase::Failed}) as i32}
fn outcome(v:OwnerAgentOutcome)->i32{(match v{
    OwnerAgentOutcome::None=>IndependentAgentOutcome::Unspecified,OwnerAgentOutcome::Completed=>IndependentAgentOutcome::Completed,OwnerAgentOutcome::Cancelled=>IndependentAgentOutcome::Cancelled,OwnerAgentOutcome::CancelledBeforeDispatch=>IndependentAgentOutcome::CancelledBeforeDispatch,OwnerAgentOutcome::Interrupted=>IndependentAgentOutcome::Interrupted,OwnerAgentOutcome::Failed=>IndependentAgentOutcome::Failed}) as i32}

pub(crate) fn request_digest(req:&NativeIndependentControlRequest)->String{digest(req)}
pub(crate) fn action_review_digest(challenge:&ReviewNativeIndependentAgentAction)->String{
    let mut value=challenge.clone();value.review_sha256.clear();digest(&value)
}
pub(crate) fn auth_review_digest(challenge:&ReviewNativeIndependentAgentAuth)->String{
    let mut value=challenge.clone();value.review_sha256.clear();digest(&value)
}

/// Client-side guard: callback only for this exact in-flight native request.
/// The reverse payload never returns raw text or any env value.
pub(crate) fn valid_action_review(req:&NativeIndependentControlRequest,challenge:&ReviewNativeIndependentAgentAction)->bool{
    let launch=|d:&NativeIndependentLaunchDetails|{
        let guard=ResultGuard::default();
        safe(&d.profile_name,256)&&d.profile_revision>0&&safe(&d.program,4096)&&sha(&d.executable_sha256)
            &&safe(&d.workspace,4096)&&d.working_directory.as_ref().is_none_or(|v|safe(v,4096)&&v==&d.workspace)
            &&d.argv.len()<=128&&d.argv.iter().all(|s|s.len()<=4096&&!s.chars().any(char::is_control)&&guard.check_bytes(s.as_bytes()).is_ok())
            &&d.environment_refs.len()<=32&&d.environment_refs.iter().all(|s|safe(s,128)&&s.bytes().all(|b|b.is_ascii_alphanumeric()||b==b'_'))
            &&safe(&d.network_summary,32*1024)&&!d.os_contained&&(1..=3600).contains(&d.timeout_seconds)
            &&d.auxiliary_inputs.len()<=16&&d.auxiliary_inputs.iter().all(|v|safe(&v.path,4096)&&sha(&v.sha256))
            &&d.config_choices.len()<=32&&d.config_choices.iter().all(|v|safe(&v.id,256)&&match &v.value{
                Some(native_independent_launch_choice::Value::Select(s))=>safe(s,256)&&guard.check_bytes(s.as_bytes()).is_ok(),
                Some(native_independent_launch_choice::Value::Boolean(_))=>true,None=>false})
            &&d.custom_prompt.as_ref().is_none_or(|s|bounded_text(s,8192)&&guard.check_bytes(s.as_bytes()).is_ok())
    };
    uuid(&challenge.review_id)&&challenge.owner_session==req.owner_session&&challenge.request_sha256==request_digest(req)
        &&challenge.review_sha256==action_review_digest(challenge)&&challenge.chat_id==req.chat_id
        &&challenge.expected_catalog_revision==req.expected_catalog_revision&&challenge.session_epoch==req.session_epoch
        &&challenge.active_turn==req.active_turn&&challenge.operation==req.operation
        &&match IndependentAgentOperation::try_from(req.operation){
            Ok(IndependentAgentOperation::Start)=>req.text.is_none()&&req.profile.as_ref().is_some_and(|p|challenge.launch.as_ref().is_some_and(|d|d.profile_revision==p.expected_profile_revision&&launch(d)))&&challenge.projected_text.is_none(),
            Ok(IndependentAgentOperation::Send)=>req.profile.is_none()&&req.text.is_some()&&challenge.launch.is_none()&&challenge.projected_text.as_ref().is_some_and(|t|bounded_text(t,MAX_NATIVE_PROMPT)&&ResultGuard::default().check_bytes(t.as_bytes()).is_ok()),
            Ok(IndependentAgentOperation::Stop|IndependentAgentOperation::Close)=>req.text.is_none()&&req.profile.is_none()&&challenge.launch.is_none()&&challenge.projected_text.is_none(),
            _=>false
        }
}
pub(crate) fn valid_auth_review(req:&NativeIndependentStatusRequest,challenge:&ReviewNativeIndependentAgentAuth)->bool{
    let mut seen=BTreeSet::new();
    uuid(&challenge.review_id)&&challenge.owner_session==req.owner_session&&challenge.chat_id==req.chat_id
        &&req.expected_epoch.as_deref()==Some(challenge.session_epoch.as_str())&&uuid(&challenge.session_epoch)
        &&challenge.review_sha256==auth_review_digest(challenge)&&!challenge.choices.is_empty()&&challenge.choices.len()<=64
        &&challenge.choices.iter().all(|c|uuid(&c.selection_id)&&seen.insert(&c.selection_id)&&safe(&c.name,256)
            &&ResultGuard::default().check_bytes(c.name.as_bytes()).is_ok())
}

struct Profiles {id:String, by_alias:BTreeMap<String,AgentProfile>}
struct View {id:String, native:OwnerAgentView}
enum PreparedEffect {Launch(IndependentLaunchReview),Control(OwnerAgentView,OwnerAgentAction)}
pub(crate) struct PreparedAction {pub(crate) challenge:ReviewNativeIndependentAgentAction,effect:PreparedEffect}
struct AuthOption {alias:String, actual_id:String, name:String}
struct AuthPending {choices:Vec<AuthOption>,reply:mpsc::SyncSender<Option<String>>,expiry:Instant}
struct AuthLane {chat:String,epoch:String,rx:mpsc::Receiver<AuthPending>,abort:Arc<AtomicBool>}
impl Drop for AuthLane {fn drop(&mut self){self.abort.store(true,Ordering::Release);}}
pub(crate) struct PreparedAuth {pub(crate) challenge:ReviewNativeIndependentAgentAuth,pending:AuthPending}

fn wait_for_native_auth(methods:&[AcpAuthMethod],tx:mpsc::SyncSender<AuthPending>,abort:Arc<AtomicBool>)->Option<String>{
    if abort.load(Ordering::Acquire)||methods.is_empty()||methods.len()>64{return None}
    let mut ids=BTreeSet::new();
    let mut choices=Vec::new();
    for method in methods{
        // ACP already filters ambiguous IDs. A malformed display label does
        // not disable other genuinely advertised and independently safe methods.
        if !ids.insert(&method.id){return None}
        if method.kind!="agent"||!safe(&method.id,256)||!safe(&method.name,256)
            ||ResultGuard::default().check_bytes(method.name.as_bytes()).is_err(){continue}
        choices.push(AuthOption{alias:new_id(),actual_id:method.id.clone(),name:method.name.clone()});
    }
    if choices.is_empty(){return None}
    let (reply,rx)=mpsc::sync_channel(1);
    let expiry=Instant::now()+AUTH_TIMEOUT;
    tx.try_send(AuthPending{choices,reply,expiry}).ok()?;
    while !abort.load(Ordering::Acquire)&&Instant::now()<expiry{
        match rx.recv_timeout(Duration::from_millis(40)){
            Ok(answer)=>return if abort.load(Ordering::Acquire){None}else{answer},
            Err(mpsc::RecvTimeoutError::Disconnected)=>return None,
            Err(mpsc::RecvTimeoutError::Timeout)=>{}
        }
    }
    None
}

pub(crate) struct NativeIndependentAgent {
    root:RootBinding,session:String,active:bool,auth_enabled:bool,
    runtime:IndependentAgentOwnerRuntime,profiles:Option<Profiles>,view:Option<View>,auth:Option<AuthLane>,
}
impl NativeIndependentAgent{
    pub(crate) fn open(config:&Path,library:&Path)->Result<Self>{
        let root=RootBinding::open(config)?;
        let runtime=IndependentAgentOwnerRuntime::open(root.path(),library,ResultGuard::default())?;
        Ok(Self{root,session:new_id(),active:false,auth_enabled:false,runtime,profiles:None,view:None,auth:None})
    }
    pub(crate) fn activate(&mut self,host:Option<&HostCapabilities>){
        self.active=host.is_some_and(|h|h.independent_chat_owner&&h.native_independent_agent_review);
        self.auth_enabled=self.active&&host.is_some_and(|h|h.native_independent_agent_auth);
    }
    pub(crate) fn active(&self)->bool{self.active}
    pub(crate) fn session(&self)->&str{if self.active{&self.session}else{""}}
    pub(crate) fn auth_enabled(&self)->bool{self.auth_enabled}
    fn authorize(&self,session:&str)->Wire<()>{
        if !self.active||session!=self.session{return Err(unavailable())}
        self.root.verify().map_err(|_|unavailable())
    }
    pub(crate) fn profiles(&mut self,req:NativeIndependentProfilesRequest)->Wire<NativeIndependentProfiles>{
        self.authorize(&req.owner_session)?;self.profiles=None;
        for name in ["agent-profiles.json","agent-profiles.json.lock"]{self.root.verify_optional_plain_file(name).map_err(|_|unavailable())?;}
        let registry=AgentRegistry::load(&self.root.path().join("agent-profiles.json")).map_err(|_|unavailable())?;
        let mut by_alias=BTreeMap::new();let mut rows=Vec::new();
        for p in registry.profiles.iter().filter(|p|p.enabled){
            if !safe(&p.name,256)||p.revision==0||ResultGuard::default().check_bytes(p.name.as_bytes()).is_err(){continue}
            // An unavailable strict isolation profile is not selectable.
            if p.require_available_process_boundary().is_err(){continue}
            let alias=new_id();by_alias.insert(alias.clone(),p.clone());
            rows.push(NativeIndependentProfileChoice{selection_id:alias,profile_revision:p.revision,name:p.name.clone()});
        }
        self.root.verify_optional_plain_file("agent-profiles.json").map_err(|_|unavailable())?;
        let id=new_id();self.profiles=Some(Profiles{id:id.clone(),by_alias});
        Ok(NativeIndependentProfiles{owner_session:self.session.clone(),list_id:id,profiles:rows})
    }
    pub(crate) fn status(&mut self,req:&NativeIndependentStatusRequest)->Wire<NativeIndependentStatus>{
        self.authorize(&req.owner_session)?;self.view=None;
        if !uuid(&req.chat_id)||req.expected_epoch.as_ref().is_some_and(|e|!uuid(e)){return Err(invalid())}
        let view=match self.runtime.status(&req.chat_id){
            Ok(view)=>view,
            Err(_)=>{
                // A revoked/invalid current chat must not leave its worker
                // waiting on a now-unreachable native authentication review.
                if self.auth.as_ref().is_some_and(|a|a.chat==req.chat_id){self.auth=None;}
                return Err(stale())
            }
        };
        if self.auth.as_ref().is_some_and(|a|a.chat==req.chat_id&&(view.epoch.as_deref()!=Some(a.epoch.as_str())||view.phase!=OwnerAgentPhase::Opening)){self.auth=None;}
        let id=new_id();
        let state=IndependentAgentStatus{owner_session:self.session.clone(),view_id:id.clone(),chat_id:req.chat_id.clone(),
            catalog_revision:view.header.revision,message_count:view.header.message_count.try_into().map_err(|_|unavailable())?,
            phase:phase(view.phase),session_epoch:view.epoch.clone(),active_turn:view.active_turn,
            active_agent_text:(!view.preview_text.is_empty()).then(||view.preview_text.clone()),
            can_start:view.can_start(),can_send:view.can_send(),can_stop:view.can_cancel(),can_close:view.can_close(),
            archive_failed:view.archive_failed,last_outcome:outcome(view.outcome),worker_reaped:view.worker_reaped};
        let preview_truncated=view.preview_truncated;
        self.view=Some(View{id,native:view});
        Ok(NativeIndependentStatus{state:Some(state),preview_truncated})
    }
    pub(crate) fn prepare_auth(&mut self,req:&NativeIndependentStatusRequest)->Wire<Option<PreparedAuth>>{
        self.authorize(&req.owner_session)?;
        let Some(auth)=self.auth.as_ref()else{return Ok(None)};
        if req.chat_id!=auth.chat||req.expected_epoch.as_deref()!=Some(auth.epoch.as_str()){return Ok(None)}
        let Some(view)=self.view.as_ref()else{return Ok(None)};
        if view.native.phase!=OwnerAgentPhase::Opening||view.native.epoch.as_deref()!=Some(auth.epoch.as_str()){return Ok(None)}
        let pending=match auth.rx.try_recv(){
            Ok(p)=>p,Err(mpsc::TryRecvError::Empty|mpsc::TryRecvError::Disconnected)=>return Ok(None),
        };
        if Instant::now()>=pending.expiry{return Ok(None)}
        let mut challenge=ReviewNativeIndependentAgentAuth{review_id:new_id(),owner_session:self.session.clone(),chat_id:auth.chat.clone(),
            session_epoch:auth.epoch.clone(),choices:pending.choices.iter().map(|v|NativeIndependentAuthChoice{selection_id:v.alias.clone(),name:v.name.clone()}).collect(),
            review_sha256:String::new()};
        challenge.review_sha256=auth_review_digest(&challenge);
        if !valid_auth_review(req,&challenge){return Err(denied())}
        Ok(Some(PreparedAuth{challenge,pending}))
    }
    pub(crate) fn finish_auth(&mut self,prepared:PreparedAuth,decision:Option<NativeIndependentAgentAuthDecision>)->Wire<()>{
        let p=prepared.pending;let challenge=prepared.challenge;
        let matched=self.auth.as_ref().is_some_and(|a|a.chat==challenge.chat_id&&a.epoch==challenge.session_epoch&&!a.abort.load(Ordering::Acquire))
            &&Instant::now()<p.expiry;
        if !matched{return Err(stale())}
        let Some(answer)=decision else{let _=p.reply.try_send(None);return Err(denied())};
        if answer.review_id!=challenge.review_id||answer.review_sha256!=challenge.review_sha256{
            let _=p.reply.try_send(None);return Err(denied())
        }
        let selected=match answer.selected_id{
            None=>None,
            Some(alias)=>match p.choices.iter().find(|v|v.alias==alias){Some(v)=>Some(v.actual_id.clone()),None=>{let _=p.reply.try_send(None);return Err(denied())}},
        };
        p.reply.try_send(selected).map_err(|_|stale())?;
        Ok(())
    }
    pub(crate) fn prepare(&mut self,req:NativeIndependentControlRequest)->Wire<PreparedAction>{
        self.authorize(&req.owner_session)?;
        let view=self.view.take().ok_or_else(stale)?;
        let v=view.native;
        if req.view_id!=view.id||req.chat_id!=v.header.id||req.expected_catalog_revision!=v.header.revision
            ||req.session_epoch!=v.epoch||req.active_turn!=v.active_turn{return Err(stale())}
        let op=IndependentAgentOperation::try_from(req.operation).map_err(|_|invalid())?;
        let (effect,launch,projected_text)=match op{
            IndependentAgentOperation::Start if v.can_start()&&req.text.is_none()=>{
                let reference=req.profile.as_ref().ok_or_else(invalid)?;
                let profiles=self.profiles.as_ref().filter(|p|p.id==reference.list_id).ok_or_else(stale)?;
                let expected=profiles.by_alias.get(&reference.selection_id).ok_or_else(stale)?;
                if expected.revision!=reference.expected_profile_revision{return Err(stale())}
                let review=self.runtime.prepare_launch(&req.chat_id,req.expected_catalog_revision,&expected.id,expected.revision).map_err(|_|stale())?;
                let r=review.launch();
                if r.profile()!=expected{return Err(stale())}
                let p=r.profile();
                let details=NativeIndependentLaunchDetails{profile_name:p.name.clone(),profile_revision:p.revision,
                    program:r.program().to_str().ok_or_else(invalid)?.into(),executable_sha256:r.sha256().into(),
                    argv:p.launch_args().map_err(|_|unavailable())?,workspace:review.workspace().to_str().ok_or_else(invalid)?.into(),
                    working_directory:r.cwd().map(|path|path.to_str().map(str::to_owned).ok_or_else(invalid)).transpose()?,
                    environment_refs:p.environment_refs.clone(),network_summary:r.network_summary(),
                    auxiliary_inputs:r.auxiliary_hashes().iter().map(|(path,hash)|Ok(NativeIndependentLaunchInput{
                        path:path.to_str().ok_or_else(invalid)?.into(),sha256:hash.clone()})).collect::<Wire<Vec<_>>>()?,
                    config_choices:p.config_choices.iter().map(|v|NativeIndependentLaunchChoice{id:v.id.clone(),value:Some(match &v.value{
                        ConfigValue::Select(s)=>native_independent_launch_choice::Value::Select(s.clone()),
                        ConfigValue::Boolean(b)=>native_independent_launch_choice::Value::Boolean(*b)})}).collect(),
                    custom_prompt:(!p.custom_prompt.trim().is_empty()).then(||p.custom_prompt.clone()),
                    persistent_auth_home:p.persistent_auth_home,os_contained:review.os_contained(),timeout_seconds:p.timeout_seconds};
                (PreparedEffect::Launch(review),Some(details),None)
            },
            IndependentAgentOperation::Send if v.can_send()&&req.profile.is_none()=>{
                let raw=req.text.as_ref().filter(|t|bounded_text(t,MAX_NATIVE_PROMPT)).ok_or_else(invalid)?;
                let projected=self.runtime.review_prompt(raw).map_err(|_|denied())?;
                if !bounded_text(&projected,MAX_NATIVE_PROMPT){return Err(invalid())}
                (PreparedEffect::Control(v,OwnerAgentAction::Send(raw.clone())),None,Some(projected))
            },
            IndependentAgentOperation::Stop if v.can_cancel()&&req.profile.is_none()&&req.text.is_none()=>
                (PreparedEffect::Control(v,OwnerAgentAction::Cancel),None,None),
            IndependentAgentOperation::Close if v.can_close()&&req.profile.is_none()&&req.text.is_none()=>
                (PreparedEffect::Control(v,OwnerAgentAction::Close),None,None),
            _=>return Err(invalid()),
        };
        let mut challenge=ReviewNativeIndependentAgentAction{review_id:new_id(),owner_session:self.session.clone(),
            request_sha256:request_digest(&req),review_sha256:String::new(),chat_id:req.chat_id.clone(),
            expected_catalog_revision:req.expected_catalog_revision,session_epoch:req.session_epoch.clone(),
            active_turn:req.active_turn,operation:req.operation,launch,projected_text};
        challenge.review_sha256=action_review_digest(&challenge);
        if !valid_action_review(&req,&challenge)||challenge.encoded_len()+128>MAX_FRAME_BYTES{return Err(denied())}
        Ok(PreparedAction{challenge,effect})
    }
    pub(crate) fn finish(&mut self,prepared:PreparedAction,decision:NativeIndependentAgentDecision)->Wire<NativeIndependentControlResult>{
        let c=prepared.challenge;
        if !decision.approved||decision.review_id!=c.review_id||decision.request_sha256!=c.request_sha256||decision.review_sha256!=c.review_sha256{return Err(denied())}
        self.authorize(&c.owner_session)?;
        match prepared.effect{
            PreparedEffect::Launch(review)=>{
                self.auth=None;
                let (tx,rx)=mpsc::sync_channel(1);
                let abort=Arc::new(AtomicBool::new(false));let callback_abort=abort.clone();let enabled=self.auth_enabled;
                let epoch=self.runtime.start(review,true,move|methods|if enabled{wait_for_native_auth(methods,tx,callback_abort)}else{None}).map_err(|_|stale())?;
                if self.auth_enabled{self.auth=Some(AuthLane{chat:c.chat_id,epoch:epoch.clone(),rx,abort});}
                Ok(NativeIndependentControlResult{applied:true,admitted_turn:None,history_persisted:true,session_epoch:Some(epoch)})
            },
            PreparedEffect::Control(view,action)=>{
                let closing=matches!(&action,OwnerAgentAction::Close);
                let receipt=self.runtime.control_reviewed(view,action,true,c.projected_text.as_deref()).map_err(|_|stale())?;
                if closing{self.auth=None;}
                Ok(NativeIndependentControlResult{applied:true,admitted_turn:receipt.admitted_turn,
                    history_persisted:receipt.history_persisted,session_epoch:None})
            },
        }
    }
    pub(crate) fn shutdown(&mut self)->Result<()>{self.auth=None;self.view=None;self.profiles=None;self.runtime.shutdown()}
}
impl Drop for NativeIndependentAgent{fn drop(&mut self){let _=self.shutdown();}}
