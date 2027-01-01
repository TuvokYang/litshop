//! Real local-only Research Owner. One reviewed project and one StudyRunner
//! for both the sole Coordinator and historical manual continuation. Native
//! reverse review is mandatory; ordinary progress/browser RPC cannot act.
use crate::{roots::RootBinding,*};
use anyhow::{ensure,Result};
use litshop_plugins::{acp::{AcpEvent,AcpConnectFailure},acp_sessions::SessionPhase,agent_profiles::{AgentLaunchReview,AgentProfile,AgentRegistry,ConfigValue,default_registry_path},execution_result_guard::ResultGuard};
use litshop_research::{native_research_owner::{NativeMainAction,NativeMainLaunchReview,NativeMainView},study_project::{StudyProject,StudyAgentRole,StudySnapshot},study_runner::StudyRunner,study_scheduler::{TaskStatus,MainWorkflowSelection,ReclaimState},task_manual_session::{TaskManualHistory,TaskManualLaunchReview,ManualSessionView,ManualAction},agent_chat_catalog::{ChatMessageCursor,ManualChatHeader}};
use prost::Message;
use sha2::{Digest,Sha256};
use std::{collections::BTreeMap,path::Path};
use uuid::Uuid;
type Wire<T>=std::result::Result<T,RpcError>;
fn unavailable()->RpcError{RpcError::new(-32150,"Native Research Owner unavailable")}
fn stale()->RpcError{RpcError::new(-32151,"Research scope, task, profile or session changed; reload")}
fn denied()->RpcError{RpcError::new(-32152,"Exact native research owner review denied or unavailable")}
fn resident_scope_error(error:RpcError)->RpcError{match error.code{-32150=>RpcError::new(-32164,"Native resident verification unavailable"),-32602=>error,_=>RpcError::new(-32165,"Native resident project or scheduler changed; reload")}}
fn graph_scope_error(error:RpcError)->RpcError{match error.code{-32150=>RpcError::new(-32160,"Native GraphControl unavailable"),-32602=>error,_=>RpcError::new(-32161,"Native graph project or scheduler changed; reload")}}
fn invalid()->RpcError{RpcError::new(-32602,"Invalid native research request")}
fn id()->String{Uuid::new_v4().to_string()}
fn uuid(v:&str)->bool{Uuid::parse_str(v).is_ok_and(|u|!u.is_nil()&&u.to_string()==v)}
fn sha(v:&str)->bool{v.len()==64&&v.bytes().all(|b|b.is_ascii_digit()||matches!(b,b'a'..=b'f'))}
fn digest(v:&impl Message)->String{format!("{:x}",Sha256::digest(v.encode_to_vec()))}
fn review_digest(v:&ReviewNativeResearchAction)->String{let mut copy=v.clone();copy.review_sha256.clear();digest(&copy)}
fn bounded(s:&str,max:usize)->bool{!s.trim().is_empty()&&s.len()<=max&&!s.chars().any(|c|c.is_control()&&!matches!(c,'\r'|'\n'|'\t'))}
const MAX_TEXT:usize=128*1024;
const MAX_PREVIEW:usize=32*1024;
fn phase(p:SessionPhase)->i32{(match p{SessionPhase::Opening=>IndependentAgentPhase::Opening,SessionPhase::Ready=>IndependentAgentPhase::Ready,SessionPhase::Running=>IndependentAgentPhase::Running,SessionPhase::Closing=>IndependentAgentPhase::Closing,SessionPhase::Closed=>IndependentAgentPhase::Closed,SessionPhase::Failed=>IndependentAgentPhase::Failed}) as i32}
fn connection_failure(failure:Option<AcpConnectFailure>)->i32{
    use AcpConnectFailure as Acp;use NativeResearchConnectionFailure as Wire;
    (match failure{None=>Wire::Unspecified,Some(Acp::Launch)=>Wire::Launch,Some(Acp::Handshake)=>Wire::Handshake,Some(Acp::NativeToolsUnavailable)=>Wire::NativeToolsUnavailable,Some(Acp::AuthenticationRequired)=>Wire::AuthenticationRequired,Some(Acp::AuthenticationUnavailable)=>Wire::AuthenticationUnavailable,Some(Acp::AuthenticationDeclined)=>Wire::AuthenticationDeclined,Some(Acp::AuthenticationFailed)=>Wire::AuthenticationFailed,Some(Acp::LoadUnsupported)=>Wire::LoadUnsupported,Some(Acp::ResumeUnsupported)=>Wire::ResumeUnsupported,Some(Acp::ConfigRejected|Acp::ToolTransportChanged)=>Wire::ConfigRejected,Some(Acp::Attach)=>Wire::Attach}) as i32
}
fn terminal(p:TaskStatus)->bool{matches!(p,TaskStatus::Succeeded|TaskStatus::Failed|TaskStatus::Cancelled|TaskStatus::Interrupted|TaskStatus::Invalidated)}
fn target(scope:&NativeResearchScope)->Wire<NativeResearchTarget>{let target=NativeResearchTarget::try_from(scope.target).map_err(|_|invalid())?;if !uuid(&scope.project_id)||scope.project_generation==0||match target{NativeResearchTarget::Main=>scope.task_id.is_some()||scope.task_revision.is_some(),NativeResearchTarget::Manual=>!scope.task_id.as_ref().is_some_and(|s|uuid(s))||!scope.task_revision.is_some_and(|r|r>0),_=>true}{return Err(invalid())}Ok(target)}
fn matches_source(scope:&NativeResearchScope,header:&ManualChatHeader)->bool{header.source.project_id==scope.project_id&&header.source.project_generation==scope.project_generation&&Some(header.source.task_id.as_str())==scope.task_id.as_deref()&&Some(header.source.task_revision)==scope.task_revision}
pub(crate) fn profile_config(l:&AgentLaunchReview,root:&Path)->Wire<NativeIndependentLaunchDetails>{
    let p=l.profile();let guard=ResultGuard::default();
    // No raw environment values or secrets. Core uses a disposable provider
    // directory; project control path is displayed for the owner only.
    let details=NativeIndependentLaunchDetails{profile_name:p.name.clone(),profile_revision:p.revision,program:l.program().to_str().ok_or_else(invalid)?.into(),executable_sha256:l.sha256().into(),argv:p.launch_args().map_err(|_|unavailable())?,workspace:root.to_str().ok_or_else(invalid)?.into(),working_directory:None,environment_refs:p.environment_refs.clone(),network_summary:l.network_summary(),auxiliary_inputs:l.auxiliary_hashes().iter().map(|(path,hash)|Ok(NativeIndependentLaunchInput{path:path.to_str().ok_or_else(invalid)?.into(),sha256:hash.clone()})).collect::<Wire<Vec<_>>>()?,config_choices:p.config_choices.iter().map(|c|NativeIndependentLaunchChoice{id:c.id.clone(),value:Some(match &c.value{ConfigValue::Select(v)=>native_independent_launch_choice::Value::Select(v.clone()),ConfigValue::Boolean(v)=>native_independent_launch_choice::Value::Boolean(*v)})}).collect(),custom_prompt:(!p.custom_prompt.trim().is_empty()).then(||p.custom_prompt.clone()),persistent_auth_home:p.persistent_auth_home,os_contained:false,timeout_seconds:p.timeout_seconds};
    if !valid_launch(&details,&guard)||l.cwd().is_some(){return Err(denied())}Ok(details)
}
pub(crate) fn valid_launch(l:&NativeIndependentLaunchDetails,guard:&ResultGuard)->bool{
    bounded(&l.profile_name,256)&&l.profile_revision>0&&bounded(&l.program,4096)&&sha(&l.executable_sha256)&&bounded(&l.workspace,4096)&&l.working_directory.is_none()&&!l.os_contained&&(1..=3600).contains(&l.timeout_seconds)
        &&l.argv.len()<=128&&l.argv.iter().all(|s|s.len()<=4096&&!s.chars().any(char::is_control)&&guard.check_bytes(s.as_bytes()).is_ok())
        &&l.environment_refs.len()<=32&&l.environment_refs.iter().all(|s|bounded(s,128)&&s.bytes().all(|b|b.is_ascii_alphanumeric()||b==b'_'))
        &&bounded(&l.network_summary,32*1024)&&guard.check_bytes(l.network_summary.as_bytes()).is_ok()
        &&l.auxiliary_inputs.len()<=16&&l.auxiliary_inputs.iter().all(|v|bounded(&v.path,4096)&&sha(&v.sha256))
        &&l.config_choices.len()<=32&&l.config_choices.iter().all(|v|bounded(&v.id,256)&&match &v.value{Some(native_independent_launch_choice::Value::Select(s))=>bounded(s,256)&&guard.check_bytes(s.as_bytes()).is_ok(),Some(native_independent_launch_choice::Value::Boolean(_))=>true,None=>false})
        &&l.custom_prompt.as_ref().is_none_or(|s|bounded(s,8192)&&guard.check_bytes(s.as_bytes()).is_ok())
}
/// Both ends independently validate the exact immutable review envelope.
pub(crate) fn valid_review(req:&NativeResearchControlRequest,v:&ReviewNativeResearchAction)->bool{
    let Some(scope)=req.scope.as_ref()else{return false};let Ok(t)=target(scope)else{return false};let Ok(op)=NativeResearchOperation::try_from(req.operation)else{return false};let guard=ResultGuard::default();
    let common=uuid(&v.review_id)&&uuid(&req.view_id)&&v.request_sha256==digest(req)&&v.review_sha256==review_digest(v)&&v.scope==req.scope&&v.view_id==req.view_id&&v.expected_revision==req.expected_revision&&v.session_epoch==req.session_epoch&&v.active_turn==req.active_turn&&v.operation==req.operation;
    common&&match op{
        NativeResearchOperation::Start=>req.text.is_none()&&req.profile.is_some()&&v.projected_text.is_none()&&v.launch.as_ref().is_some_and(|l|valid_launch(l,&guard))
            &&if t==NativeResearchTarget::Main{req.workflow.is_some()&&req.workflow==v.workflow&&v.system_prompt.as_ref().is_some_and(|s|bounded(s,32*1024)&&guard.check_bytes(s.as_bytes()).is_ok())&&v.source_attempt_id.is_none()&&v.prior_manual_id.is_none()&&v.prior_manual_revision.is_none()}
            else{req.workflow.is_none()&&v.workflow.is_none()&&v.system_prompt.is_none()&&v.source_attempt_id.as_ref().is_some_and(|s|uuid(s))&&v.prior_manual_id.as_ref().is_none_or(|s|uuid(s))&&v.prior_manual_id.is_some()==v.prior_manual_revision.is_some()&&v.prior_manual_revision.is_none_or(|r|r>0)},
        NativeResearchOperation::Send|NativeResearchOperation::Reclaim=>req.profile.is_none()&&req.workflow.is_none()&&v.launch.is_none()&&v.workflow.is_none()&&v.system_prompt.is_none()&&v.source_attempt_id.is_none()&&v.prior_manual_id.is_none()&&v.prior_manual_revision.is_none()&&req.text.as_ref().is_some_and(|s|bounded(s,MAX_TEXT))&&v.projected_text.as_ref().is_some_and(|s|bounded(s,MAX_TEXT)&&guard.check_bytes(s.as_bytes()).is_ok())&&(op!=NativeResearchOperation::Reclaim||t==NativeResearchTarget::Manual),
        NativeResearchOperation::Stop|NativeResearchOperation::Close=>req.text.is_none()&&req.profile.is_none()&&req.workflow.is_none()&&v.projected_text.is_none()&&v.launch.is_none()&&v.system_prompt.is_none()&&v.workflow.is_none()&&v.source_attempt_id.is_none()&&v.prior_manual_id.is_none()&&v.prior_manual_revision.is_none(),
        _=>false,
    }
}
struct Choice{profile:AgentProfile,binding:Option<String>}
struct Profiles{scope:NativeResearchScope,id:String,choices:BTreeMap<String,Choice>}
enum LiveView{Main(NativeMainView),Manual(ManualSessionView),None}
struct View{status:NativeResearchStatus,live:LiveView}
enum Effect{MainStart(NativeMainLaunchReview),ManualStart(TaskManualLaunchReview),Main(NativeMainView,NativeMainAction),Manual(ManualSessionView,ManualAction),Reclaim(ManualSessionView,String)}
pub(crate) struct Prepared{pub challenge:ReviewNativeResearchAction,effect:Effect}
pub(crate) struct NativeResearchOwner{
    root:RootBinding,config:RootBinding,library:RootBinding,project:StudyProject,reviewed_project:StudySnapshot,session:String,runner:Option<StudyRunner>,profiles:Option<Profiles>,view:Option<View>,guard:ResultGuard,
    preview_epoch:Option<String>,preview_turn:Option<u64>,preview:String,truncated:bool,
    graph:crate::native_graph_control::GraphLane,
    resident:crate::native_resident_verification::ResidentLane,
    originals:crate::native_resident_original::OriginalLane,
    replacement_enabled:bool,rules_read_enabled:bool,rules_write:crate::native_owner_rules_write::OwnerRulesWriteLane,
}
impl NativeResearchOwner{
    pub(crate) fn open(root:&Path,config:&Path,library:&Path,expected_project:&str,expected_generation:u64)->Result<Self>{
        ensure!(uuid(expected_project)&&expected_generation>0,"Exact selected research identity required");
        let root_binding=RootBinding::open(root)?;let config_binding=RootBinding::open(config)?;let library_binding=RootBinding::open(library)?;ensure!(root_binding.path()==root&&config_binding.path()==config&&library_binding.path()==library,"Canonical owner roots required");let root=root_binding;let config=config_binding;let library=library_binding;
        ensure!(config.path().file_name().is_some_and(|s|s=="litshop")&&default_registry_path()?.parent()==Some(config.path()),"Explicit native research configuration root required");
        litshop_research::study_project::validate_disjoint(root.path(),config.path())?;litshop_research::study_project::validate_disjoint(config.path(),library.path())?;
        config.verify_optional_plain_file("agent-profiles.json")?;let project=StudyProject::open(root.path(),library.path())?;library.verify()?;
        let reviewed_project=project.snapshot()?;ensure!(reviewed_project.id==expected_project&&reviewed_project.generation==expected_generation,"Selected research identity differs from reviewed root");
        Ok(Self{root,config,library,project,reviewed_project,session:id(),runner:None,profiles:None,view:None,guard:ResultGuard::default(),preview_epoch:None,preview_turn:None,preview:String::new(),truncated:false,graph:Default::default(),resident:Default::default(),originals:Default::default(),replacement_enabled:false,rules_read_enabled:false,rules_write:Default::default()})
    }
    pub(crate) fn activate(&mut self,host:Option<&HostCapabilities>)->Result<()>{
        self.rules_write.activate(false,false,false,false);
        if host.is_some_and(|h|h.native_research_review){self.root.verify()?;self.config.verify()?;self.library.verify()?;self.project.revalidate()?;
            // Explicit local owner stdio admission obtains the sole writer;
            // ordinary read clients never open/recover a scheduler.
            self.runner=Some(StudyRunner::new_with_result_guard(self.project.open_reviewed_native_schedule(&self.reviewed_project)?,8,self.guard.clone())?);
            self.replacement_enabled=host.is_some_and(|h|h.native_task_replacement_review);
            self.rules_read_enabled=host.is_some_and(|h|h.native_owner_rules_read);
            self.graph.enable(host.is_some_and(|h|h.native_graph_review));
            self.resident.enable(host.is_some_and(|h|h.native_resident_review));
            self.originals.enable(host.is_some_and(|h|h.native_resident_review&&h.native_resident_original_editor));
        }Ok(())
    }
    pub(crate) fn active(&self)->bool{self.runner.is_some()}
    pub(crate) fn session(&self)->&str{if self.active(){&self.session}else{""}}
    fn authorize(&self,scope:&NativeResearchScope)->Wire<StudySnapshot>{
        if !self.active()||scope.owner_session!=self.session{return Err(unavailable())}target(scope)?;
        self.root.verify().map_err(|_|unavailable())?;self.config.verify().map_err(|_|unavailable())?;self.library.verify().map_err(|_|unavailable())?;self.config.verify_optional_plain_file("agent-profiles.json").map_err(|_|unavailable())?;self.project.revalidate().map_err(|_|stale())?;
        let snapshot=self.project.snapshot().map_err(|_|stale())?;if snapshot!=self.reviewed_project||snapshot.id!=scope.project_id||snapshot.generation!=scope.project_generation{return Err(stale())}Ok(snapshot)
    }
    /// On a failed request from the actual pinned owner/project, discard
    /// disposable source copies. A foreign or malformed scope is not itself
    /// evidence that the true owner changed.
    fn authorize_current(&mut self,scope:&NativeResearchScope)->Wire<StudySnapshot>{
        let result=self.authorize(scope);
        if result.as_ref().is_err_and(|e|e.code!=-32602)&&scope.owner_session==self.session&&scope.project_id==self.reviewed_project.id&&scope.project_generation==self.reviewed_project.generation{self.originals.clear();}
        result
    }
    fn runner(&self)->Wire<&StudyRunner>{self.runner.as_ref().ok_or_else(unavailable)}
    fn runner_mut(&mut self)->Wire<&mut StudyRunner>{self.runner.as_mut().ok_or_else(unavailable)}
    fn poll(&mut self)->Wire<()>{if self.runner_mut()?.poll().is_err(){self.originals.clear();return Err(stale())}self.runner_mut()?.native_owner_notices();if let Some(runner)=self.runner.as_ref(){self.originals.reconcile(&self.project,runner,&self.library);}Ok(())}
    fn exact_terminal(&self,scope:&NativeResearchScope)->Wire<bool>{let board=self.runner()?.dashboard().map_err(|_|stale())?;Ok(board.schedule.tasks.iter().any(|t|Some(t.id.as_str())==scope.task_id.as_deref()&&Some(t.revision)==scope.task_revision&&terminal(t.status)&&t.active_run.is_none()&&board.timelines.get(&t.id).is_some_and(|l|l.last_run.is_some())))}
    fn history_header(&self,scope:&NativeResearchScope,conversation:Option<&str>)->Wire<Option<ManualChatHeader>>{
        let task=scope.task_id.as_deref().ok_or_else(invalid)?;let h=TaskManualHistory::open(&self.project).map_err(|_|stale())?;
        for page in 0..32u64{let rows=h.list(task,page*32,32).map_err(|_|stale())?;let n=rows.len();if let Some(row)=rows.into_iter().find(|r|matches_source(scope,r)&&conversation.is_none_or(|id|r.chat.id==id)){return Ok(Some(row))}if n<32{break}}
        Ok(None)
    }
    pub(crate) fn profiles(&mut self,request:NativeResearchProfilesRequest)->Wire<NativeResearchProfiles>{
        self.profiles=None;let scope=request.scope.ok_or_else(invalid)?;let snapshot=self.authorize(&scope)?;self.poll()?;let role=target(&scope)?;
        if role==NativeResearchTarget::Manual&&!self.exact_terminal(&scope)?{return Err(stale())}
        let registry=AgentRegistry::load(&self.config.path().join("agent-profiles.json")).map_err(|_|stale())?;let mut choices=BTreeMap::new();let mut rows=Vec::new();
        if role==NativeResearchTarget::Main{
            let routes=self.project.role_routing().map_err(|_|stale())?;
            for b in routes.bindings(&snapshot).into_iter().filter(|b|!b.retired&&b.role==StudyAgentRole::Coordinator){if let Some(p)=registry.profiles.iter().find(|p|p.id==b.profile_id&&b.role.allows_profile(p)&&p.cwd.is_none()){
                if rows.len()==64{break}let alias=id();if !bounded(&p.name,256)||self.guard.check_bytes(p.name.as_bytes()).is_err(){continue}rows.push(NativeResearchProfileChoice{selection_id:alias.clone(),profile_revision:p.revision,name:p.name.clone(),role:ResearchRole::Coordinator as i32});choices.insert(alias,Choice{profile:p.clone(),binding:Some(b.id)});
            }}
        }else{for p in registry.profiles.iter().filter(|p|p.enabled&&p.cwd.is_none()){if rows.len()==64{break}if !bounded(&p.name,256)||self.guard.check_bytes(p.name.as_bytes()).is_err(){continue}let alias=id();rows.push(NativeResearchProfileChoice{selection_id:alias.clone(),profile_revision:p.revision,name:p.name.clone(),role:ResearchRole::Unspecified as i32});choices.insert(alias,Choice{profile:p.clone(),binding:None});}}
        let list_id=id();self.profiles=Some(Profiles{scope:scope.clone(),id:list_id.clone(),choices});Ok(NativeResearchProfiles{scope:Some(scope),list_id,profiles:rows})
    }
    fn main_preview(&mut self,main:Option<&NativeMainView>)->Wire<()> {
        let updates=self.runner_mut()?.native_coordinator_updates().map_err(|_|stale())?;
        let Some(main)=main else{return Ok(())};if self.preview_epoch.as_deref()!=Some(&main.epoch){self.preview_epoch=Some(main.epoch.clone());self.preview_turn=None;self.preview.clear();self.truncated=false;}
        for u in updates{if let AcpEvent::AgentText{text}=u.event{if u.local_id!=main.progress.conversation_id{continue}if self.preview_turn!=u.turn{self.preview_turn=u.turn;self.preview.clear();self.truncated=false;}if self.guard.check_bytes(text.as_bytes()).is_err(){self.preview.clear();self.truncated=true;continue}let remain=MAX_PREVIEW.saturating_sub(self.preview.len());let mut n=text.len().min(remain);while !text.is_char_boundary(n){n-=1}self.preview.push_str(&text[..n]);self.truncated|=n<text.len();if self.guard.check_bytes(self.preview.as_bytes()).is_err(){self.preview.clear();self.truncated=true;}}}
        Ok(())
    }
    pub(crate) fn status(&mut self,request:NativeResearchStatusRequest)->Wire<NativeResearchStatus>{
        self.view=None;let scope=request.scope.ok_or_else(invalid)?;let snapshot=self.authorize_current(&scope)?;self.poll()?;let faulted=self.runner()?.faulted();let kind=target(&scope)?;let mut status=NativeResearchStatus{scope:Some(scope.clone()),view_id:id(),revision:self.runner()?.snapshot().map_err(|_|stale())?.revision,phase:IndependentAgentPhase::Disconnected as i32,worker_reaped:true,..Default::default()};
        let live=if kind==NativeResearchTarget::Main{
            let main=self.runner_mut()?.native_coordinator_status().map_err(|_|stale())?;self.main_preview(main.as_ref())?;
            match main{Some(v)=>{status.revision=v.progress.revision;status.conversation_id=Some(v.progress.conversation_id.clone());status.phase=phase(v.phase);status.session_epoch=Some(v.epoch.clone());status.active_turn=v.active_turn;status.completed_turn=v.completed_turn;status.can_send=!faulted&&v.can_send();status.can_stop=!faulted&&v.can_cancel();status.can_close=!faulted&&v.can_close();status.worker_reaped=false;status.archive_failed=faulted;status.connection_failure=connection_failure(v.connection_failure);let active_preview=v.phase==SessionPhase::Running&&v.active_turn.is_some()&&self.preview_turn==v.active_turn;status.preview_text=(active_preview&&!self.preview.is_empty()).then(||self.preview.clone());status.preview_truncated=active_preview&&self.truncated;LiveView::Main(v)},None=>{if let Some(v)=self.runner()?.native_coordinator_progress().map_err(|_|stale())?{status.revision=v.revision;status.conversation_id=Some(v.conversation_id);}let failure=self.runner()?.native_coordinator_connection_failure();status.connection_failure=connection_failure(failure);status.worker_reaped=!self.runner()?.native_coordinator_live();status.archive_failed=faulted;if failure.is_some()||faulted{status.phase=IndependentAgentPhase::Failed as i32;}else if !status.worker_reaped{status.phase=IndependentAgentPhase::Closing as i32;}status.can_start=status.worker_reaped&&!faulted;LiveView::None}}
        }else{
            let exact=self.exact_terminal(&scope)?;let manual_live=self.runner()?.native_manual_live();let v=self.runner_mut()?.native_manual_status();
            let current=match v{Ok(v)=>Some(v),Err(_) if !manual_live=>None,Err(_)=>return Err(stale())};
            let records=self.runner()?.native_reclaim_history(&self.project,&snapshot,scope.task_id.as_ref().unwrap()).map_err(|_|stale())?;
            if let Some(r)=records.iter().rev().find(|r|Some(r.request.terminal_revision)==scope.task_revision){status.reclaim_id=Some(r.request.request_id.clone());status.reclaim_state=match r.state{ReclaimState::Requested=>NativeResearchReclaimState::Requested,ReclaimState::Approved{..}=>NativeResearchReclaimState::Approved,ReclaimState::Rejected{..}=>NativeResearchReclaimState::Rejected,ReclaimState::Consumed{..}=>NativeResearchReclaimState::Consumed} as i32;}
            if let Some(v)=current.filter(|v|matches_source(&scope,&v.header)){
                status.revision=v.header.chat.revision;status.history_revision=Some(v.header.chat.revision);status.history_message_count=v.header.chat.message_count.try_into().map_err(|_|stale())?;status.conversation_id=Some(v.header.chat.id.clone());status.phase=phase(v.phase);status.session_epoch=Some(v.epoch.clone());status.active_turn=v.active_turn;status.preview_text=(v.phase==SessionPhase::Running&&!v.preview.is_empty()).then(||v.preview.clone());status.preview_truncated=v.phase==SessionPhase::Running&&v.preview_truncated;status.archive_failed=v.archive_failed||faulted;status.connection_failure=connection_failure(v.connection_failure);status.worker_reaped=v.worker_reaped;status.can_start=exact&&v.worker_reaped&&!status.archive_failed;status.can_send=exact&&!faulted&&v.can_send();status.can_stop=!faulted&&v.can_cancel();status.can_close=!faulted&&v.can_close();status.can_reclaim=status.can_send&&self.runner()?.native_reclaim_available();LiveView::Manual(v)
            }else{if let Some(h)=self.history_header(&scope,None)?{status.conversation_id=Some(h.chat.id.clone());status.history_revision=Some(h.chat.revision);status.history_message_count=h.chat.message_count.try_into().map_err(|_|stale())?;}status.archive_failed=faulted;status.can_start=exact&&!manual_live&&!faulted;status.worker_reaped=!manual_live;LiveView::None}
        };
        if self.replacement_enabled()&&kind==NativeResearchTarget::Manual {
            // This is a capability observation, never an actual replacement
            // review. A busy or uncertain owner must reload after reaping.
            status.can_replace=Some(status.worker_reaped&&!status.archive_failed&&status.active_turn.is_none()&&!status.can_send&&!status.can_stop&&!status.can_close
                &&self.replacement_available(&scope));
        }
        self.view=Some(View{status:status.clone(),live});Ok(status)
    }
    pub(crate) fn history(&self,req:NativeResearchHistoryRequest)->Wire<NativeResearchHistory>{
        let scope=req.scope.ok_or_else(invalid)?;self.authorize(&scope)?;if target(&scope)?!=NativeResearchTarget::Manual||!uuid(&req.conversation_id)||req.expected_revision==0||!(1..=32).contains(&req.limit){return Err(invalid())}
        let row=self.history_header(&scope,Some(&req.conversation_id))?.filter(|h|h.chat.revision==req.expected_revision).ok_or_else(stale)?;let cursor=req.cursor.unwrap_or_default();
        let page=TaskManualHistory::open(&self.project).map_err(|_|stale())?.page(&req.conversation_id,req.expected_revision,ChatMessageCursor{message_index:cursor.message_index as usize,byte_offset:cursor.byte_offset as usize},req.limit as usize).map_err(|_|stale())?.filter(|p|p.header==row.chat).ok_or_else(stale)?;
        let summary=IndependentChatSummary{chat_id:row.chat.id,revision:row.chat.revision,title:row.chat.title,message_count:row.chat.message_count.try_into().map_err(|_|stale())?,workspace_state:IndependentWorkspaceState::Unavailable as i32};
        let chunks=page.chunks.into_iter().map(|c|IndependentChatText{message_index:c.message_index as u32,byte_offset:c.byte_offset as u32,human:c.human,text:c.text,message_complete:c.message_complete}).collect::<Vec<_>>();
        if chunks.iter().any(|c|self.guard.check_bytes(c.text.as_bytes()).is_err()){return Err(denied())}self.authorize(&scope)?;
        Ok(NativeResearchHistory{scope:Some(scope),history:Some(IndependentChatHistory{summary:Some(summary),chunks,next:page.next.map(|c|IndependentChatCursor{message_index:c.message_index as u32,byte_offset:c.byte_offset as u32})})})
    }
    pub(crate) fn prepare(&mut self,request:NativeResearchControlRequest)->Wire<Prepared>{
        let scope=request.scope.clone().ok_or_else(invalid)?;self.authorize(&scope)?;let kind=target(&scope)?;let view=self.view.take().ok_or_else(stale)?;
        if view.status.scope.as_ref()!=Some(&scope)||view.status.view_id!=request.view_id||view.status.revision!=request.expected_revision||view.status.session_epoch!=request.session_epoch||view.status.active_turn!=request.active_turn{return Err(stale())}
        let op=NativeResearchOperation::try_from(request.operation).map_err(|_|invalid())?;let mut launch=None;let mut workflow=None;let mut system_prompt=None;let mut projected_text=None;let mut source_attempt_id=None;let mut prior_manual_id=None;let mut prior_manual_revision=None;
        let effect=match op{
            NativeResearchOperation::Start if view.status.can_start&&request.text.is_none()=>{
                let pr=request.profile.as_ref().ok_or_else(invalid)?;let list=self.profiles.as_ref().filter(|p|p.id==pr.list_id&&p.scope==scope).ok_or_else(stale)?;
                let selected=list.choices.get(&pr.selection_id).filter(|c|c.profile.revision==pr.expected_profile_revision).ok_or_else(stale)?;let expected=selected.profile.clone();let binding=selected.binding.clone();let project=self.project.clone();
                if kind==NativeResearchTarget::Main{let w=request.workflow.clone().ok_or_else(invalid)?;let sel=MainWorkflowSelection{metadata:w.metadata,checklist:w.checklist,delegate:w.delegate,result_proposal:w.result_proposal};
                    let review=self.runner_mut()?.prepare_native_coordinator(&project,binding.as_deref().ok_or_else(stale)?,sel).map_err(|_|stale())?;if review.review().profile()!=&expected{return Err(stale())}launch=Some(profile_config(review.review().launch(),project.root())?);system_prompt=Some(review.review().prompt().to_owned());workflow=Some(w);Effect::MainStart(review)
                }else{if request.workflow.is_some()||!self.exact_terminal(&scope)?{return Err(stale())}let review=self.runner_mut()?.prepare_native_manual(&project,scope.task_id.as_deref().ok_or_else(invalid)?,scope.task_revision.ok_or_else(invalid)?,&expected.id,expected.revision).map_err(|_|stale())?;if review.launch().profile()!=&expected{return Err(stale())}launch=Some(profile_config(review.launch(),project.root())?);source_attempt_id=Some(review.source().attempt_id.clone().ok_or_else(stale)?);prior_manual_id=review.prior().map(|h|h.chat.id.clone());prior_manual_revision=review.prior().map(|h|h.chat.revision);Effect::ManualStart(review)}
            },
            NativeResearchOperation::Send|NativeResearchOperation::Reclaim if request.profile.is_none()&&request.workflow.is_none()=>{
                let raw=request.text.as_ref().filter(|t|bounded(t,MAX_TEXT)).ok_or_else(invalid)?;let text=self.guard.project_prompt(raw).map_err(|_|denied())?;if !bounded(&text,MAX_TEXT){return Err(invalid())}projected_text=Some(text.clone());
                match (op,view.live){(NativeResearchOperation::Send,LiveView::Main(v)) if view.status.can_send=>Effect::Main(v,NativeMainAction::Send(text)),(NativeResearchOperation::Send,LiveView::Manual(v)) if view.status.can_send=>Effect::Manual(v,ManualAction::Send(text)),(NativeResearchOperation::Reclaim,LiveView::Manual(v)) if view.status.can_reclaim&&text.chars().count()<=128=>Effect::Reclaim(v,text),_=>return Err(invalid())}
            },
            NativeResearchOperation::Stop|NativeResearchOperation::Close if request.text.is_none()&&request.profile.is_none()&&request.workflow.is_none()=>match (op,view.live){(NativeResearchOperation::Stop,LiveView::Main(v)) if view.status.can_stop=>Effect::Main(v,NativeMainAction::Cancel),(NativeResearchOperation::Stop,LiveView::Manual(v)) if view.status.can_stop=>Effect::Manual(v,ManualAction::Cancel),(NativeResearchOperation::Close,LiveView::Main(v)) if view.status.can_close=>Effect::Main(v,NativeMainAction::Close),(NativeResearchOperation::Close,LiveView::Manual(v)) if view.status.can_close=>Effect::Manual(v,ManualAction::Close),_=>return Err(invalid())},_=>return Err(invalid()),
        };
        let mut challenge=ReviewNativeResearchAction{review_id:id(),request_sha256:digest(&request),review_sha256:String::new(),scope:Some(scope),view_id:request.view_id.clone(),expected_revision:request.expected_revision,session_epoch:request.session_epoch.clone(),active_turn:request.active_turn,operation:request.operation,launch,projected_text,workflow,system_prompt,source_attempt_id,prior_manual_id,prior_manual_revision};challenge.review_sha256=review_digest(&challenge);
        if !valid_review(&request,&challenge)||challenge.encoded_len()+128>MAX_FRAME_BYTES{return Err(denied())}Ok(Prepared{challenge,effect})
    }
    pub(crate) fn finish(&mut self,prepared:Prepared,decision:NativeResearchActionDecision)->Wire<NativeResearchControlResult>{
        let c=prepared.challenge;if !decision.approved||decision.review_id!=c.review_id||decision.request_sha256!=c.request_sha256||decision.review_sha256!=c.review_sha256{return Err(denied())}self.authorize(c.scope.as_ref().ok_or_else(invalid)?)?;
        let mut out=NativeResearchControlResult{applied:true,history_persisted:true,..Default::default()};match prepared.effect{
            Effect::MainStart(r)=>{self.runner_mut()?.start_native_coordinator(r,true).map_err(|_|stale())?;let view=self.runner_mut()?.native_coordinator_status().map_err(|_|stale())?.ok_or_else(stale)?;out.session_epoch=Some(view.epoch);},
            Effect::ManualStart(r)=>{out.session_epoch=Some(self.runner_mut()?.start_native_manual(r,true,|_|None).map_err(|_|stale())?);},
            Effect::Main(v,a)=>{out.admitted_turn=self.runner_mut()?.native_coordinator_control(v,a,true).map_err(|_|stale())?;if out.admitted_turn.is_some(){out.history_persisted=false;out.history_pending=true;}}
            Effect::Manual(v,a)=>{let receipt=self.runner_mut()?.native_manual_control(v,a,true).map_err(|_|stale())?;out.admitted_turn=receipt.admitted_turn;out.history_persisted=receipt.history_persisted;},
            Effect::Reclaim(v,reason)=>{let r=self.runner_mut()?.native_manual_request_reclaim(v,reason,true).map_err(|_|stale())?;out.reclaim_id=Some(r.request.request_id);}
        }Ok(out)
    }
    pub(crate) fn replacement_enabled(&self)->bool{self.active()&&self.replacement_enabled}
    fn replacement_available(&self,scope:&NativeResearchScope)->bool{
        self.runner.as_ref().is_some_and(|r|!r.faulted()&&!r.native_manual_live()&&
            scope.task_id.as_ref().zip(scope.task_revision).is_some_and(|(id,rev)|r.native_task_replacement_available_at(&self.project,id,rev,&self.config.path().join("agent-profiles.json")).unwrap_or(false)))
    }
    pub(crate) fn replacement_prepare(&mut self,req:NativeTaskReplacementRequest)->Wire<crate::native_task_replacement::PreparedReplacement>{
        use crate::native_task_replacement as replacement;
        if !self.replacement_enabled(){return Err(replacement::unavailable())}
        let scope=req.scope.as_ref().ok_or_else(invalid)?;
        if target(scope)?!=NativeResearchTarget::Manual{return Err(invalid())}
        self.authorize(scope).map_err(|_|replacement::stale())?;
        let view=self.view.take().ok_or_else(replacement::stale)?;
        if view.status.scope.as_ref()!=Some(scope)||view.status.view_id!=req.view_id||view.status.revision!=req.expected_revision
            ||view.status.session_epoch!=req.session_epoch||view.status.active_turn!=req.active_turn||view.status.can_replace!=Some(true)
            ||!view.status.worker_reaped||view.status.archive_failed||req.active_turn.is_some(){return Err(replacement::stale())}
        let draft=replacement::draft(&req,&self.guard)?;
        self.poll().map_err(|_|replacement::stale())?;
        if !self.replacement_available(scope){return Err(replacement::stale())}
        let review=self.runner()?.review_native_task_replacement_at(&self.project,scope.task_id.as_deref().ok_or_else(invalid)?,scope.task_revision.ok_or_else(invalid)?,draft,&self.config.path().join("agent-profiles.json")).map_err(|_|replacement::stale())?;
        replacement::prepare(req,review,&self.guard)
    }
    pub(crate) fn replacement_finish(&mut self,prepared:crate::native_task_replacement::PreparedReplacement,decision:NativeTaskReplacementDecision)->Wire<NativeTaskReplacementResult>{
        use crate::native_task_replacement as replacement;
        if !self.replacement_enabled(){return Err(replacement::unavailable())}
        if !replacement::approved(&prepared,&decision,&self.guard){return Err(replacement::denied())}
        let scope=prepared.challenge.request.as_ref().and_then(|r|r.scope.as_ref()).ok_or_else(invalid)?;
        self.authorize(scope).map_err(|_|replacement::stale())?;
        self.poll().map_err(|_|replacement::stale())?;
        if !self.replacement_available(scope){return Err(replacement::stale())}
        // Recheck the reviewed scheduler head before attempting the exact
        // atomic mutation. Any unexpected error during apply is not a retry
        // invitation: the client must reload durable history.
        let head=prepared.challenge.preview.as_ref().ok_or_else(invalid)?.schedule_revision;
        if self.runner()?.snapshot().map_err(|_|replacement::stale())?.revision!=head{return Err(replacement::stale())}
        let project=self.project.clone();let registry=self.config.path().join("agent-profiles.json");
        let result=self.runner_mut()?.apply_native_task_replacement_at(&project,prepared.review,true,&registry).map_err(|_|replacement::uncertain())?;
        replacement::result(&prepared.challenge,result)
    }
    pub(crate) fn rules_read_enabled(&self)->bool{self.active()&&self.rules_read_enabled}
    pub(crate) fn owner_rules_read(&self,request:NativeOwnerRulesRead)->Wire<NativeOwnerRulesView>{
        use crate::owner_rules_read as rules;
        if !self.rules_read_enabled(){return Err(rules::unavailable())}
        let scope=request.scope.ok_or_else(rules::invalid)?;
        let level=rules::scope_level(&scope)?;
        if level==NativeOwnerRuleLevel::Global||scope.owner_session!=self.session{return Err(rules::invalid())}
        let research_scope=NativeResearchScope{owner_session:scope.owner_session.clone(),project_id:scope.project_id.clone().ok_or_else(rules::invalid)?,
            project_generation:scope.project_generation.ok_or_else(rules::invalid)?,target:NativeResearchTarget::Main as i32,task_id:None,task_revision:None};
        let snapshot=self.authorize(&research_scope).map_err(|_|rules::stale())?;
        rules::verify_rules_store(&self.config).map_err(|_|rules::stale())?;
        let review=self.runner()?.prepare_owner_rules_project(&self.config.path().join("agent-profiles.json"),&self.project,&snapshot,scope.task_id.as_deref(),vec![]).map_err(|_|rules::stale())?;
        // Exact requested task revision must equal the revision held by the
        // runner's read fence, not a stale task title or current session guess.
        if review.task_revision()!=scope.task_revision{return Err(rules::stale())}
        let view=rules::checked_view(scope,review.expected_revision(),review.current_rules(),&self.guard).map_err(|_|rules::stale())?;
        self.authorize(&research_scope).map_err(|_|rules::stale())?;
        rules::verify_rules_store(&self.config).map_err(|_|rules::stale())?;
        Ok(view) // same sole runner, no reopened scheduler/no active reassembly
    }

    /// Private authoring gate: no public method or startup enables it.
    pub(crate) fn enable_rules_writer(&mut self,startup:bool,review_host:bool,cancellable_input:bool){
        let active=self.rules_read_enabled();self.rules_write.activate(active,startup,review_host,cancellable_input);
    }
    pub(crate) fn rules_writer_enabled(&self)->bool{self.rules_read_enabled()&&self.rules_write.enabled()}
    fn check_rules_write_scope(&self,scope:&NativeOwnerRuleScope)->Wire<StudySnapshot>{
        use crate::owner_rules_read as rules;
        if !self.rules_read_enabled()||!self.rules_write.enabled(){return Err(rules::unavailable())}
        if rules::scope_level(scope)?==NativeOwnerRuleLevel::Global||scope.owner_session!=self.session{return Err(rules::invalid())}
        let native=NativeResearchScope{owner_session:scope.owner_session.clone(),project_id:scope.project_id.clone().ok_or_else(rules::invalid)?,
            project_generation:scope.project_generation.ok_or_else(rules::invalid)?,target:NativeResearchTarget::Main as i32,task_id:None,task_revision:None};
        let snapshot=self.authorize(&native).map_err(|_|rules::stale())?;
        rules::verify_rules_store(&self.config).map_err(|_|rules::stale())?;
        Ok(snapshot)
    }
    pub(crate) fn open_rules_edit(&mut self,req:crate::native_owner_rules_write::OpenEdit)->Wire<crate::native_owner_rules_write::EditView>{
        use crate::{native_owner_rules_write::HeldReview,owner_rules_read as rules};
        self.rules_write.invalidate();
        let snapshot=self.check_rules_write_scope(&req.scope)?;
        let registry=self.config.path().join("agent-profiles.json");
        let review=self.runner()?.prepare_owner_rules_project(&registry,&self.project,&snapshot,req.scope.task_id.as_deref(),vec![])
            .map_err(|_|rules::stale())?;
        self.check_rules_write_scope(&req.scope)?;
        self.rules_write.open(req,HeldReview::Research(review),&self.guard)
    }
    pub(crate) fn prepare_rules_commit(&mut self,req:crate::native_owner_rules_write::CommitEdit)
        ->Wire<crate::native_owner_rules_write::PreparedRulesCommit>{
        use crate::{native_owner_rules_write::HeldReview,owner_rules_read as rules};
        let mut held=self.rules_write.take_edit(&req)?;
        self.check_rules_write_scope(held.scope())?;
        let registry=self.config.path().join("agent-profiles.json");
        let HeldReview::Research(review)=&mut held.review else{return Err(rules::stale())};
        let runner=self.runner()?;
        runner.verify_owner_rules_project_review(&registry,review).map_err(|_|rules::stale())?;
        runner.set_owner_rules_draft(&registry,review,req.next_rules.clone()).map_err(|_|rules::stale())?;
        self.check_rules_write_scope(&req.scope)?;
        self.rules_write.prepare(held,&req)
    }
    pub(crate) fn apply_rules_commit(&mut self,prepared:crate::native_owner_rules_write::PreparedRulesCommit,
        decision:&crate::native_owner_rules_write::RulesDecision)->Wire<litshop_research::owner_rule_policy::OwnerRuleEditResult>{
        use crate::{native_owner_rules_write::{HeldReview,verify_after_commit},owner_rules_read as rules};
        let scope=prepared.challenge().view.scope.clone();
        let (review,_guard,approved)=self.rules_write.redeem(prepared,decision,&scope)?;
        let HeldReview::Research(review)=review else{return Err(rules::stale())};
        let registry=self.config.path().join("agent-profiles.json");
        let current=self.check_rules_write_scope(&scope).is_ok();
        // Real guarded domain review consumes original row and actual sole
        // StudyRunner owner. No active prompt/profile/tools are refreshed.
        let result=self.runner()?.approve_owner_rules_project_guarded(&registry,review,approved&&current);
        Ok(verify_after_commit(result,||self.check_rules_write_scope(&scope).is_ok()))
    }
    pub(crate) fn graph_enabled(&self)->bool{self.active()&&self.graph.enabled()}
    pub(crate) fn graph_view(&mut self,request:NativeGraphViewRequest)->Wire<NativeGraphView>{
        if !self.graph_enabled(){return Err(RpcError::new(-32160,"Native GraphControl unavailable"))}let scope=request.scope.as_ref().ok_or_else(invalid)?;if target(scope)?!=NativeResearchTarget::Main{return Err(invalid())}
        let snapshot=self.authorize(scope).map_err(graph_scope_error)?;self.poll().map_err(graph_scope_error)?;let runner=self.runner.as_ref().ok_or_else(unavailable)?;
        self.graph.view(&self.project,&snapshot,runner,request,&self.guard)
    }
    pub(crate) fn graph_prepare(&mut self,request:NativeGraphControlRequest)->Wire<crate::native_graph_control::PreparedGraph>{
        if !self.graph_enabled(){return Err(RpcError::new(-32160,"Native GraphControl unavailable"))}let scope=request.scope.as_ref().ok_or_else(invalid)?;if target(scope)?!=NativeResearchTarget::Main{return Err(invalid())}
        let snapshot=self.authorize(scope).map_err(graph_scope_error)?;self.poll().map_err(graph_scope_error)?;let runner=self.runner.as_ref().ok_or_else(unavailable)?;
        self.graph.prepare(&self.project,&snapshot,runner,request,&self.guard)
    }
    pub(crate) fn graph_finish(&mut self,prepared:crate::native_graph_control::PreparedGraph,decision:NativeGraphActionDecision)->Wire<NativeGraphControlResult>{
        if !self.graph_enabled(){return Err(RpcError::new(-32160,"Native GraphControl unavailable"))}let scope=prepared.challenge.request.as_ref().and_then(|r|r.scope.as_ref()).ok_or_else(invalid)?;
        let snapshot=self.authorize(scope).map_err(graph_scope_error)?;self.poll().map_err(graph_scope_error)?;let runner=self.runner.as_mut().ok_or_else(unavailable)?;
        self.graph.finish(&self.project,&snapshot,runner,prepared,decision)
    }
    pub(crate) fn resident_enabled(&self)->bool{self.active()&&self.resident.enabled()}
    pub(crate) fn resident_original_enabled(&self)->bool{self.resident_enabled()&&self.originals.enabled()}
    pub(crate) fn resident_original_list(&mut self,request:NativeResidentOriginalListRequest)->Wire<NativeResidentOriginalList>{
        if !self.resident_original_enabled(){return Err(RpcError::new(-32164,"Native original source unavailable"))}
        let scope=request.source.as_ref().and_then(|s|s.scope.as_ref()).ok_or_else(invalid)?;
        self.authorize_current(scope).map_err(resident_scope_error)?;
        self.poll().map_err(resident_scope_error)?;let runner=self.runner.as_ref().ok_or_else(unavailable)?;
        self.originals.list(&self.project,runner,&self.library,request,&self.guard)
    }
    pub(crate) fn resident_original_open(&mut self,request:NativeResidentOriginalOpenRequest)->Wire<NativeResidentOriginalDisplay>{
        if !self.resident_original_enabled(){return Err(RpcError::new(-32164,"Native original source unavailable"))}
        let scope=request.source.as_ref().and_then(|s|s.scope.as_ref()).ok_or_else(invalid)?.clone();
        self.authorize_current(&scope).map_err(resident_scope_error)?;
        self.poll().map_err(resident_scope_error)?;let runner=self.runner.as_ref().ok_or_else(unavailable)?;
        let prepared=self.originals.prepare(&self.project,runner,&self.library,&self.config,request,&self.guard)?;
        // Actor may have changed during the bounded original copy. Poll,
        // reauthorize and verify exact source/manifest before exposing URI.
        self.authorize_current(&scope).map_err(resident_scope_error)?;self.poll().map_err(resident_scope_error)?;
        let runner=self.runner.as_ref().ok_or_else(unavailable)?;self.originals.finish(&self.project,runner,&self.library,prepared)
    }
    pub(crate) fn resident_view(&mut self,request:NativeResidentViewRequest)->Wire<NativeResidentView>{
        if !self.resident_enabled(){return Err(RpcError::new(-32164,"Native resident verification unavailable"))}let scope=request.scope.as_ref().ok_or_else(invalid)?;if target(scope)?!=NativeResearchTarget::Main{return Err(invalid())}
        self.authorize_current(scope).map_err(resident_scope_error)?;self.poll().map_err(resident_scope_error)?;let runner=self.runner.as_ref().ok_or_else(unavailable)?;
        self.resident.view(&self.project,runner,request,&self.guard)
    }
    pub(crate) fn resident_prepare(&mut self,request:NativeResidentControlRequest)->Wire<crate::native_resident_verification::PreparedResident>{
        if !self.resident_enabled(){return Err(RpcError::new(-32164,"Native resident verification unavailable"))}let scope=request.scope.as_ref().ok_or_else(invalid)?;if target(scope)?!=NativeResearchTarget::Main{return Err(invalid())}
        self.authorize_current(scope).map_err(resident_scope_error)?;self.poll().map_err(resident_scope_error)?;let runner=self.runner.as_mut().ok_or_else(unavailable)?;
        self.resident.prepare(&self.project,runner,request,&self.guard)
    }
    pub(crate) fn resident_finish(&mut self,prepared:crate::native_resident_verification::PreparedResident,decision:NativeResidentActionDecision)->Wire<NativeResidentControlResult>{
        if !self.resident_enabled(){return Err(RpcError::new(-32164,"Native resident verification unavailable"))}let scope=prepared.challenge.request.as_ref().and_then(|r|r.scope.as_ref()).ok_or_else(invalid)?;
        self.authorize_current(scope).map_err(resident_scope_error)?;self.poll().map_err(resident_scope_error)?;let runner=self.runner.as_mut().ok_or_else(unavailable)?;
        self.resident.finish(&self.project,runner,prepared,decision,&self.guard)
    }
    pub(crate) fn shutdown(&mut self)->Result<()>{self.graph.enable(false);self.resident.enable(false);self.originals.enable(false);self.replacement_enabled=false;self.rules_read_enabled=false;self.rules_write.activate(false,false,false,false);self.view=None;self.profiles=None;if let Some(runner)=self.runner.take(){runner.shutdown_blocking()?;}Ok(())}
}
impl Drop for NativeResearchOwner{fn drop(&mut self){let _=self.shutdown();}}

#[cfg(all(test,unix))]
mod rules_write_tests{
    use super::*;
    use crate::native_owner_rules_write::{rules_digest,OpenEdit,EditView,CommitEdit,PreparedRulesCommit,RulesDecision};
    use litshop_research::{owner_rule_policy::{OwnerRuleEditFailure,OwnerRuleEditReceipt},study_scheduler::TaskSpec};
    use std::{path::PathBuf,process::Command};

    // Actual NativeResearchOwner::open requires the device registry root.
    // Use one isolated subprocess, never change the global test runner
    // environment or point the fixture at a user's real configuration.
    #[test]
    fn native_research_rules_writer_wrapper_checks_actual_scope_and_root()->Result<()>{
        let temp=tempfile::tempdir()?;
        let root=temp.path().canonicalize()?.join(format!("litshop-rules-writer-fixture-{}",Uuid::new_v4()));
        std::fs::create_dir(&root)?;
        for name in ["config/litshop","home","cache","data","tmp"]{std::fs::create_dir_all(root.join(name))?;}
        const WORKER:&str="native_research_owner::rules_write_tests::isolated_native_research_rules_writer";
        let output=Command::new(std::env::current_exe()?).args(["--exact",WORKER,"--ignored","--nocapture"])
            .env_clear().env("HOME",root.join("home")).env("XDG_CONFIG_HOME",root.join("config"))
            .env("XDG_CACHE_HOME",root.join("cache")).env("XDG_DATA_HOME",root.join("data"))
            .env("TMPDIR",root.join("tmp")).env("LITSHOP_RULES_WRITER_FIXTURE",&root).output()?;
        let stdout=String::from_utf8_lossy(&output.stdout);
        assert!(output.status.success()&&stdout.contains(&format!("test {WORKER} ... ok")),
            "Isolated native Rules owner fixture failed or did not run:\n{}\n{}",stdout,String::from_utf8_lossy(&output.stderr));
        Ok(())
    }
    fn spec(title:&str)->TaskSpec{
        TaskSpec{title:title.into(),prompt:"Inspect the evidence".into(),dependencies:vec![],parent_id:None,prompt_config:None}
    }
    fn request(scope:NativeOwnerRuleScope,revision:u64,rules:&[String])->OpenEdit{
        OpenEdit{scope,saved_revision:revision,old_rules_sha256:rules_digest(rules)}
    }
    fn edit(view:&EditView,text:&str)->CommitEdit{
        CommitEdit{scope:view.scope.clone(),edit_view_id:view.edit_view_id.clone(),saved_revision:view.saved_revision,
            old_rules_sha256:view.old_rules_sha256.clone(),next_rules:vec![text.into()]}
    }
    fn yes(p:&PreparedRulesCommit)->RulesDecision{
        let c=p.challenge();
        RulesDecision{scope:c.view.scope.clone(),edit_view_id:c.view.edit_view_id.clone(),review_id:c.review_id.clone(),
            request_sha256:c.request_sha256.clone(),review_sha256:c.review_sha256.clone(),approved:true}
    }
    fn saved(owner:&NativeResearchOwner,scope:&NativeOwnerRuleScope)->Wire<NativeOwnerRulesView>{
        owner.owner_rules_read(NativeOwnerRulesRead{scope:Some(scope.clone())})
    }

    #[test]
    #[ignore="private isolated native Rules owner fixture only"]
    fn isolated_native_research_rules_writer()->Result<()>{
        let root=PathBuf::from(std::env::var_os("LITSHOP_RULES_WRITER_FIXTURE").ok_or_else(||anyhow::anyhow!("Isolated fixture root required"))?);
        let suffix=root.file_name().and_then(|n|n.to_str()).and_then(|n|n.strip_prefix("litshop-rules-writer-fixture-"))
            .ok_or_else(||anyhow::anyhow!("Fresh isolated fixture required"))?;
        ensure!(Uuid::parse_str(suffix)?.get_version_num()==4&&root.canonicalize()?==root,"Invalid isolated fixture identity");
        let config=root.join("config/litshop");let lib=root.join("library");
        let registry=config.join("agent-profiles.json");let db=config.join("study-owner-rules.sqlite3");
        ensure!(!lib.exists()&&!root.join("studies").exists()&&!registry.exists()&&!db.exists(),"Fixture refuses existing records");
        assert_eq!(default_registry_path()?,registry);
        drop(litshop_core::Library::open(&lib)?);
        let project=StudyProject::create(&root.join("studies"),&lib,"Rules wrapper fixture","")?;
        let snapshot=project.snapshot()?;let project_root=project.root().to_owned();
        let control=project_root.join("schedule");std::fs::create_dir(&control)?;
        drop(litshop_research::study_scheduler::StudyStore::create(&control,"Rules wrapper fixture","")?);drop(project);
        let host=HostCapabilities{native_research_review:true,native_owner_rules_read:true,..Default::default()};
        let mut owner=NativeResearchOwner::open(&project_root,&config,&lib,&snapshot.id,snapshot.generation)?;
        owner.activate(Some(&host))?;
        let task=owner.runner_mut()?.store_mut()?.add_task(spec("Original task"))?;
        let other=owner.runner_mut()?.store_mut()?.add_task(spec("Unrelated task"))?;
        let rev=owner.runner()?.snapshot()?.tasks.iter().find(|t|t.id==task).unwrap().revision;
        let other_rev=owner.runner()?.snapshot()?.tasks.iter().find(|t|t.id==other).unwrap().revision;
        let research=NativeOwnerRuleScope{owner_session:owner.session().into(),level:NativeOwnerRuleLevel::Research as i32,
            project_id:Some(snapshot.id.clone()),project_generation:Some(snapshot.generation),task_id:None,task_revision:None};
        let mut scope=NativeOwnerRuleScope{level:NativeOwnerRuleLevel::Task as i32,
            task_id:Some(task.clone()),task_revision:Some(rev),..research.clone()};
        assert!(owner.open_rules_edit(request(scope.clone(),0,&[])).is_err());
        owner.enable_rules_writer(true,true,true);
        for bad in [
            NativeOwnerRuleScope{owner_session:id(),..scope.clone()},
            NativeOwnerRuleScope{project_id:Some(id()),..scope.clone()},
            NativeOwnerRuleScope{project_generation:Some(snapshot.generation+1),..scope.clone()},
            NativeOwnerRuleScope{task_id:Some(id()),..scope.clone()},
            NativeOwnerRuleScope{task_revision:Some(rev+1),..scope.clone()},
        ]{assert!(owner.open_rules_edit(request(bad,0,&[])).is_err());}
        let view=owner.open_rules_edit(request(scope.clone(),0,&[]))?;
        let mut cross=edit(&view,"Do not cross task");
        cross.scope.task_id=Some(other.clone());cross.scope.task_revision=Some(other_rev);
        assert!(owner.prepare_rules_commit(cross).is_err());assert!(!db.exists());
        let view=owner.open_rules_edit(request(scope.clone(),0,&[]))?;
        owner.runner_mut()?.store_mut()?.edit_task(&task,rev,spec("Changed task"))?;
        assert!(owner.prepare_rules_commit(edit(&view,"Stale task draft")).is_err());assert!(!db.exists());
        scope.task_revision=Some(owner.runner()?.snapshot()?.tasks.iter().find(|t|t.id==task).unwrap().revision);
        let view=owner.open_rules_edit(request(scope.clone(),0,&[]))?;
        let prepared=owner.prepare_rules_commit(edit(&view,"Stale before apply"))?;let approval=yes(&prepared);
        owner.runner_mut()?.store_mut()?.edit_task(&task,scope.task_revision.unwrap(),spec("Changed again"))?;
        assert!(matches!(owner.apply_rules_commit(prepared,&approval)?,Err(OwnerRuleEditFailure::BeforeCommit{..})));assert!(!db.exists());
        scope.task_revision=Some(owner.runner()?.snapshot()?.tasks.iter().find(|t|t.id==task).unwrap().revision);
        let view=owner.open_rules_edit(request(scope.clone(),0,&[]))?;
        let prepared=owner.prepare_rules_commit(edit(&view,"Owner cancelled task rule"))?;let approval=yes(&prepared);
        let cancel=prepared.cancellation();assert!(cancel.cancel());
        assert_eq!(owner.apply_rules_commit(prepared,&approval)?,Err(OwnerRuleEditFailure::BeforeCommit{cancelled:true,catalog_initialization_attempted:false}));
        assert!(!cancel.cancel());assert!(!db.exists());
        // Positive control through actual wrapper writes only exact task row.
        let view=owner.open_rules_edit(request(scope.clone(),0,&[]))?;
        let prepared=owner.prepare_rules_commit(edit(&view,"Current task rule"))?;let approval=yes(&prepared);
        assert_eq!(owner.apply_rules_commit(prepared,&approval)??,OwnerRuleEditReceipt{revision:1,changed:true});
        let old=saved(&owner,&scope)?;assert_eq!(old.rules,vec!["Current task rule"]);assert_eq!(old.saved_revision,1);
        assert!(saved(&owner,&research)?.rules.is_empty());
        assert!(saved(&owner,&NativeOwnerRuleScope{task_id:Some(other.clone()),task_revision:Some(other_rev),..scope.clone()})?.rules.is_empty());
        let view=owner.open_rules_edit(request(scope.clone(),1,&old.rules))?;
        let prepared=owner.prepare_rules_commit(edit(&view,"Do not write to replacement root"))?;let approval=yes(&prepared);
        let original=config.with_file_name("original-litshop");std::fs::rename(&config,&original)?;
        std::fs::create_dir(&config)?;
        assert!(matches!(owner.apply_rules_commit(prepared,&approval)?,Err(OwnerRuleEditFailure::BeforeCommit{..})));
        assert!(!db.exists(),"replacement root must not receive a catalog");
        assert!(saved(&owner,&scope).is_err(),"replacement root must not disclose Rules");
        std::fs::remove_dir(&config)?;std::fs::rename(&original,&config)?;
        assert_eq!(saved(&owner,&scope)?,old);
        // The prior owner cannot redeem an outstanding review into a new
        // selected owner session even with identical project/config root.
        let view=owner.open_rules_edit(request(scope.clone(),1,&old.rules))?;
        let prepared=owner.prepare_rules_commit(edit(&view,"Do not replay across owners"))?;let approval=yes(&prepared);
        owner.shutdown()?;
        let mut next=NativeResearchOwner::open(&project_root,&config,&lib,&snapshot.id,snapshot.generation)?;
        next.activate(Some(&host))?;next.enable_rules_writer(true,true,true);
        assert_ne!(next.session(),scope.owner_session);
        assert!(next.apply_rules_commit(prepared,&approval).is_err());assert!(saved(&next,&scope).is_err());
        scope.owner_session=next.session().into();
        let current=saved(&next,&scope)?;assert_eq!(current.saved_revision,1);assert_eq!(current.rules,old.rules);
        next.shutdown()?;Ok(())
    }
}
