//! Native local settings authority; separate from the ordinary read-only
//! research/browser lane and metadata writer. No user-supplied path via RPC,
//! no profile command, provider launch, credential reads, or scope changes.
use crate::{roots::RootBinding, *};
use anyhow::Result;
use litshop_plugins::{
    agent_profiles::{AgentRegistry,AgentRoleKind,ResearchTransport},
    agent_settings_projection::{profile_rows,network_rows,PreparedRoleChange},
    approval_policy::ApprovalMode,
};
use sha2::{Digest,Sha256};
use std::path::Path;
type Wire<T> = std::result::Result<T,RpcError>;

fn missing()->RpcError{RpcError::new(-32070,"Owner agent settings were not enabled at startup")}
fn changed()->RpcError{RpcError::new(-32071,"Agent settings changed or unavailable; refresh the reviewed view")}
fn invalid()->RpcError{RpcError::new(-32602,"Invalid agent settings request")}
fn uuid()->String{uuid::Uuid::new_v4().to_string()}
fn role_to_wire(role:AgentRoleKind)->i32{
    (match role{AgentRoleKind::Coordinator=>AgentSettingsRole::Coordinator,AgentRoleKind::Executor=>AgentSettingsRole::Executor,
        AgentRoleKind::Verifier=>AgentSettingsRole::Verifier,AgentRoleKind::Writer=>AgentSettingsRole::Writer,
        AgentRoleKind::Reviewer=>AgentSettingsRole::Reviewer,AgentRoleKind::Translator=>AgentSettingsRole::Translator,
        AgentRoleKind::Assistant=>AgentSettingsRole::Assistant}) as i32
}
fn wire_to_role(role:i32)->Wire<AgentRoleKind>{
    Ok(match AgentSettingsRole::try_from(role).map_err(|_|invalid())?{
        AgentSettingsRole::Coordinator=>AgentRoleKind::Coordinator,
        AgentSettingsRole::Executor=>AgentRoleKind::Executor,
        AgentSettingsRole::Verifier=>AgentRoleKind::Verifier,
        AgentSettingsRole::Writer=>AgentRoleKind::Writer,
        AgentSettingsRole::Reviewer=>AgentRoleKind::Reviewer,
        AgentSettingsRole::Translator=>AgentRoleKind::Translator,
        AgentSettingsRole::Assistant=>AgentRoleKind::Assistant,
        AgentSettingsRole::Unspecified=>return Err(invalid()),
    })
}
fn mode(m:ApprovalMode)->i32{
    (match m{ApprovalMode::Manual=>AgentSettingsApprovalMode::Manual,ApprovalMode::ScopedAuto=>AgentSettingsApprovalMode::ScopedAuto,
        ApprovalMode::Reviewer=>AgentSettingsApprovalMode::Reviewer}) as i32
}
fn transport(t:ResearchTransport)->i32{
    (match t{ResearchTransport::Native=>AgentSettingsTransport::Native,ResearchTransport::Xml=>AgentSettingsTransport::Xml,
        ResearchTransport::Both=>AgentSettingsTransport::Both}) as i32
}
struct View{id:String,registry:AgentRegistry}
pub(crate) struct PreparedReview{pub(crate) challenge:ReviewAgentSettingsRole,change:PreparedRoleChange}
pub(crate) struct AgentSettingsOwner{
    root:RootBinding,
    session:String,
    startup_role_writes:bool,
    owner_active:bool,
    role_review_active:bool,
    view:Option<View>,
}
impl AgentSettingsOwner{
    pub(crate) fn open(root:&Path,allow_role_writes:bool)->Result<Self>{
        let value=Self{root:RootBinding::open(root)?,session:uuid(),startup_role_writes:allow_role_writes,
            owner_active:false,role_review_active:false,view:None};
        // Read and validate only; absent registry is a truthful empty catalog,
        // not creation. Root must already exist and be physically bound.
        value.read_registry()?;
        Ok(value)
    }
    pub(crate) fn activate(&mut self,host:Option<&HostCapabilities>){
        self.owner_active=host.is_some_and(|h|h.agent_settings_owner);
        self.role_review_active=self.owner_active&&self.startup_role_writes&&host.is_some_and(|h|h.agent_role_review);
    }
    pub(crate) fn active(&self)->bool{self.owner_active}
    pub(crate) fn session(&self)->&str{if self.owner_active{&self.session}else{""}}
    pub(crate) fn can_review(&self)->bool{self.role_review_active}
    fn registry_path(&self)->std::path::PathBuf{self.root.path().join("agent-profiles.json")}
    fn verify_controls(&self,profile_id:Option<&str>)->Result<()>{
        self.root.verify_optional_plain_file("agent-profiles.json")?;
        self.root.verify_optional_plain_file("agent-profiles.json.lock")?;
        if let Some(id)=profile_id{
            self.root.verify_optional_plain_file(&format!("agent-use-{:x}.lock",Sha256::digest(id.as_bytes())))?;
        }
        Ok(())
    }
    fn read_registry(&self)->Result<AgentRegistry>{
        self.verify_controls(None)?;
        let registry=AgentRegistry::load(&self.registry_path())?;
        self.verify_controls(None)?;
        Ok(registry)
    }
    fn issue_view(&mut self)->Wire<AgentSettingsProfiles>{
        let registry=self.read_registry().map_err(|_|changed())?;
        let rows=profile_rows(&registry).map_err(|_|changed())?;
        let routes=(||->Result<_>{
            self.root.verify_optional_plain_file("network-routes.json")?;
            let routes=network_rows(&registry,&self.root.path().join("network-routes.json"))?;
            self.root.verify_optional_plain_file("network-routes.json")?;
            Ok(routes)
        })().ok();
        let resources=(||->Result<_>{
            let verify=||->Result<()>{
                for file in ["study-extensions.sqlite3","study-extensions.sqlite3-journal","study-extensions.sqlite3-wal","study-extensions.sqlite3-shm"]{
                    self.root.verify_optional_plain_file(file)?;
                }Ok(())
            };
            verify()?;
            let resources=litshop_research::study_extensions::global_builtin_selections(&self.registry_path())?
                .into_iter().map(|r|AgentSettingsGlobalResource{id:r.id,name:r.name,module:r.module.into(),selected:r.selected}).collect::<Vec<_>>();
            verify()?;Ok(resources)
        })().ok();
        // Optional categories fail independently; they never invent a
        // default on corruption or enable a new settings capability.
        self.verify_controls(None).map_err(|_|changed())?;
        let profiles=rows.into_iter().map(|p| {
            let network=routes.as_ref().and_then(|rows|rows.get(&p.id)).map(|n|AgentSettingsNetwork{mode:n.mode.into(),source:n.source.into()});
            Ok(AgentSettingsProfile{
            id:p.id,revision:p.revision,name:p.name,enabled:p.enabled,
            roles:p.roles.into_iter().map(role_to_wire).collect(),
            declared_provider:p.provider,context_budget:p.context_budget,transport:transport(p.transport),
            tool_count:u32::try_from(p.tool_count).map_err(|_|changed())?,
            edit:mode(p.policies.edit),delete:mode(p.policies.delete),execute:mode(p.policies.execute),external:mode(p.policies.external),
            model:p.model,thinking:p.thinking,model_configured:Some(p.model_configured),thinking_configured:Some(p.thinking_configured),
            connection:Some(AgentSettingsConnection{kind:p.connection.kind.into(),timeout_seconds:u32::try_from(p.connection.timeout_seconds).map_err(|_|changed())?,
                working_directory:p.connection.working_directory.into(),environment_ref_count:u32::try_from(p.connection.environment_ref_count).map_err(|_|changed())?,
                persistent_auth:p.connection.persistent_auth,require_os_isolation:p.connection.require_os_isolation,os_isolation_available:p.connection.os_isolation_available}),
            prompt:Some(AgentSettingsPrompt{template:p.prompt.template.into(),custom_configured:p.prompt.custom_configured}),
            network,
        })}).collect::<Wire<Vec<_>>>()?;
        let id=uuid();
        let reply=AgentSettingsProfiles{settings_session:self.session.clone(),view_id:id.clone(),
            profiles,role_review_available:self.role_review_active,global_resources_available:resources.is_some(),global_resources:resources.unwrap_or_default()};
        self.view=Some(View{id,registry});
        Ok(reply)
    }
    pub(crate) fn list(&mut self,request:ListAgentSettingsProfiles)->Wire<AgentSettingsProfiles>{
        if !self.owner_active||request.settings_session!=self.session{return Err(missing())}
        self.issue_view()
    }
    pub(crate) fn prepare(&mut self,request:ChangeAgentSettingsRole)->Wire<PreparedReview>{
        if !self.role_review_active||request.settings_session!=self.session{return Err(missing())}
        let role=wire_to_role(request.role)?;
        let view=self.view.take().ok_or_else(changed)?;
        if request.view_id!=view.id{return Err(changed())}
        let reviewed=view.registry.profiles.iter().find(|p|p.id==request.profile_id).ok_or_else(changed)?;
        if reviewed.revision!=request.expected_profile_revision||reviewed.roles.allows(role)==request.enabled{return Err(changed())}
        self.verify_controls(Some(&request.profile_id)).map_err(|_|changed())?;
        let change=PreparedRoleChange::prepare(&self.registry_path(),&request.profile_id,request.expected_profile_revision,role,request.enabled).map_err(|_|changed())?;
        if !change.matches_registry(&view.registry){return Err(changed())}
        self.verify_controls(Some(&request.profile_id)).map_err(|_|changed())?;
        let challenge=ReviewAgentSettingsRole{review_id:uuid(),profile_name:reviewed.name.clone(),old_enabled:reviewed.roles.allows(role),requested:Some(request)};
        Ok(PreparedReview{challenge,change})
    }
    pub(crate) fn finish(&mut self,prepared:PreparedReview,decision:AgentSettingsRoleDecision)->Wire<AgentSettingsRoleResult>{
        self.view=None;
        let request=prepared.challenge.requested.as_ref().ok_or_else(invalid)?;
        if !self.role_review_active||request.settings_session!=self.session
            ||decision.review_id!=prepared.challenge.review_id||decision.requested.as_ref()!=Some(request){
            return Err(invalid());
        }
        self.verify_controls(Some(&request.profile_id)).map_err(|_|changed())?;
        let updated=prepared.change.confirm(decision.approved).map_err(|_|changed())?;
        // Once confirm returned success the change is committed. A later
        // projection error must not claim it was denied or rolled back;
        // return actual outcome and omit unavailable refreshed snapshot.
        let snapshot=if self.verify_controls(Some(&request.profile_id)).is_ok(){self.issue_view().ok()}else{None};
        Ok(AgentSettingsRoleResult{applied:updated.is_some(),snapshot})
    }
}
